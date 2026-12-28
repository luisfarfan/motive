//! Shared OAuth pieces: PKCE, the loopback redirect listener, the token set
//! kept in the vault and cancel-aware waiting. No platform specifics here.
use super::{
    http::{form_decode, percent_decode},
    vault::Secret,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// `len` characters from the PKCE unreserved alphabet, from the system CSPRNG.
pub fn random_token(len: usize) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut bytes = vec![0u8; len];
    unsafe { libc::arc4random_buf(bytes.as_mut_ptr().cast(), bytes.len()) };
    // 64 symbols: masking six bits is unbiased.
    bytes
        .iter()
        .map(|b| ALPHABET[(b & 63) as usize] as char)
        .collect()
}
pub fn base64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..=chunk.len() {
            out.push(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}
/// RFC 7636 S256: BASE64URL(SHA256(ASCII(verifier))), no padding.
pub fn pkce_challenge(verifier: &str) -> String {
    base64url(&Sha256::digest(verifier.as_bytes()))
}

/// What one connected account keeps in the vault. Serialised only into the
/// vault item; there is no Serialize impl to reuse by accident.
pub struct Tokens {
    pub access: Secret,
    pub refresh: Option<Secret>,
    pub expires_at: u64,
    pub scopes: Vec<String>,
}
impl Tokens {
    /// From a token endpoint reply (`access_token`, `refresh_token`,
    /// `expires_in`, `scope` as a string or an array).
    pub fn from_reply(reply: &Value, now: u64) -> anyhow::Result<Self> {
        let access = reply["access_token"]
            .as_str()
            .filter(|t| !t.is_empty() && t.len() <= 4096)
            .ok_or_else(|| anyhow::anyhow!("TOKEN_RESPONSE_INVALID"))?;
        let scopes = match &reply["scope"] {
            Value::String(text) => text.split_whitespace().map(str::to_owned).collect(),
            Value::Array(items) => items
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect(),
            _ => Vec::new(),
        };
        Ok(Self {
            access: Secret::from_string(access.to_owned()),
            refresh: reply["refresh_token"]
                .as_str()
                .filter(|t| !t.is_empty() && t.len() <= 4096)
                .map(|t| Secret::from_string(t.to_owned())),
            expires_at: now.saturating_add(reply["expires_in"].as_u64().unwrap_or(0)),
            scopes,
        })
    }
    pub fn to_vault(&self) -> Secret {
        Secret::from_string(
            json!({"version":1,"access_token":self.access.expose_str(),
                "refresh_token":self.refresh.as_ref().map(Secret::expose_str),
                "expires_at":self.expires_at,"scopes":self.scopes})
            .to_string(),
        )
    }
    pub fn from_vault(secret: &Secret) -> anyhow::Result<Self> {
        let value: Value = serde_json::from_slice(secret.expose())
            .map_err(|_| anyhow::anyhow!("CONNECTOR_SECRET_INVALID"))?;
        anyhow::ensure!(value["version"] == 1, "CONNECTOR_SECRET_INVALID");
        Ok(Self {
            access: Secret::from_string(
                value["access_token"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("CONNECTOR_SECRET_INVALID"))?
                    .to_owned(),
            ),
            refresh: value["refresh_token"]
                .as_str()
                .map(|t| Secret::from_string(t.to_owned())),
            expires_at: value["expires_at"].as_u64().unwrap_or(0),
            scopes: value["scopes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect(),
        })
    }
}

/// Sleeps in short steps so a cancel is noticed within about 100 ms.
pub fn wait(duration: Duration, cancel: &AtomicBool) -> anyhow::Result<()> {
    let end = Instant::now() + duration;
    loop {
        anyhow::ensure!(!cancel.load(Ordering::Relaxed), "CONNECT_CANCELLED");
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(());
        }
        std::thread::sleep(left.min(Duration::from_millis(100)));
    }
}

/// The local end of an authorization-code redirect. Bound to loopback only,
/// accepts one valid callback for the expected path and `state`, then closes.
pub struct Loopback {
    listeners: Vec<TcpListener>,
    pub port: u16,
    path: &'static str,
}
pub enum Callback {
    Code(Secret),
    /// The platform's `error` value. Workers report one fixed code instead;
    /// only the stand-in tests read the text.
    Denied(#[cfg_attr(not(test), allow(dead_code))] String),
}
impl Loopback {
    /// `port` 0 picks a free port (Google's desktop rule); a fixed port is for
    /// providers that match the registered redirect URI exactly. `localhost`
    /// additionally listens on `[::1]`, where a browser may resolve it first.
    pub fn bind(port: u16, path: &'static str, localhost: bool) -> anyhow::Result<Self> {
        let v4 = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))
            .map_err(|_| anyhow::anyhow!("REDIRECT_PORT_UNAVAILABLE"))?;
        let port = v4.local_addr()?.port();
        v4.set_nonblocking(true)?;
        let mut listeners = vec![v4];
        if localhost
            && let Ok(v6) = TcpListener::bind(SocketAddr::from((Ipv6Addr::LOCALHOST, port)))
        {
            v6.set_nonblocking(true)?;
            listeners.push(v6);
        }
        Ok(Self {
            listeners,
            port,
            path,
        })
    }
    pub fn wait(
        &self,
        state: &str,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> anyhow::Result<Callback> {
        let end = Instant::now() + timeout;
        loop {
            anyhow::ensure!(!cancel.load(Ordering::Relaxed), "CONNECT_CANCELLED");
            anyhow::ensure!(Instant::now() < end, "AUTHORIZATION_EXPIRED");
            let mut idle = true;
            for listener in &self.listeners {
                if let Ok((stream, peer)) = listener.accept() {
                    idle = false;
                    if !peer.ip().is_loopback() {
                        continue;
                    }
                    if let Some(callback) = self.serve(stream, state) {
                        return Ok(callback);
                    }
                }
            }
            if idle {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
    fn serve(&self, mut stream: TcpStream, state: &str) -> Option<Callback> {
        stream.set_nonblocking(false).ok()?;
        stream.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
        stream
            .set_write_timeout(Some(Duration::from_secs(3)))
            .ok()?;
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 1024];
        while !buffer.windows(4).any(|w| w == b"\r\n\r\n") && buffer.len() < 16 * 1024 {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => buffer.extend_from_slice(&chunk[..n]),
            }
        }
        let head = String::from_utf8_lossy(&buffer);
        let target = head
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("GET "))
            .and_then(|rest| rest.split(' ').next())
            .unwrap_or("");
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let params = form_decode(query);
        let get = |name: &str| {
            params
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.clone())
        };
        let expected_path = percent_decode(path).is_some_and(|p| p == self.path);
        let result = if !expected_path || get("state").as_deref() != Some(state) {
            // Favicon probes, stray requests and forged callbacks change nothing.
            None
        } else if let Some(code) = get("code").filter(|c| !c.is_empty() && c.len() <= 2048) {
            Some(Callback::Code(Secret::from_string(code)))
        } else {
            Some(Callback::Denied(
                get("error").unwrap_or_else(|| "invalid_request".into()),
            ))
        };
        let (status, text) = match &result {
            Some(Callback::Code(_)) => (
                "200 OK",
                "Cuenta autorizada. Ya puedes cerrar esta pestaña y volver a Motive.",
            ),
            Some(Callback::Denied(_)) => (
                "200 OK",
                "La autorización no se completó. Vuelve a Motive para intentarlo de nuevo.",
            ),
            None => ("404 Not Found", "Motive no esperaba esta solicitud."),
        };
        let body = format!(
            "<!doctype html><html lang=\"es\"><meta charset=\"utf-8\"><title>Motive</title>\
             <body style=\"font:15px -apple-system,sans-serif;margin:48px;color:#16181d\">\
             <h1 style=\"font-size:22px\">Motive</h1><p>{text}</p></body></html>"
        );
        let _ = write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
             Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.flush();
        result
    }
}

/// RFC 3339 UTC timestamp for a Unix time (YouTube's `scheduledStartTime`).
pub fn rfc3339(unix: u64) -> String {
    let days = (unix / 86_400) as i64;
    let seconds = unix % 86_400;
    // Civil-from-days, Howard Hinnant's algorithm.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        seconds / 3600,
        seconds % 3600 / 60,
        seconds % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pkce_matches_the_rfc_7636_appendix_b_vector() {
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        assert_eq!(base64url(b"f"), "Zg");
        assert_eq!(base64url(b"fo"), "Zm8");
        assert_eq!(base64url(b"foo"), "Zm9v");
        let verifier = random_token(64);
        assert_eq!(verifier.len(), 64);
        assert!(
            verifier
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        );
        assert_ne!(verifier, random_token(64));
    }
    #[test]
    fn timestamps_are_rfc_3339_utc() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(rfc3339(1_798_502_399), "2026-12-28T23:59:59Z");
    }
    #[test]
    fn token_sets_roundtrip_through_the_vault_format_only() {
        let reply =
            json!({"access_token":"at","refresh_token":"rt","expires_in":14400,"scope":["a","b"]});
        let tokens = Tokens::from_reply(&reply, 100).unwrap();
        assert_eq!(tokens.expires_at, 14500);
        let restored = Tokens::from_vault(&tokens.to_vault()).unwrap();
        assert_eq!(restored.access.expose_str(), "at");
        assert_eq!(restored.refresh.unwrap().expose_str(), "rt");
        assert_eq!(restored.scopes, ["a", "b"]);
        assert_eq!(
            Tokens::from_reply(&json!({"access_token":"x","scope":"a b"}), 0)
                .unwrap()
                .scopes,
            ["a", "b"]
        );
        assert!(Tokens::from_reply(&json!({"access_token":""}), 0).is_err());
        assert!(Tokens::from_reply(&json!({"error":"invalid_grant"}), 0).is_err());
    }
    fn callback(port: u16, target: &str) -> String {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        write!(stream, "GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        reply
    }
    #[test]
    fn loopback_ignores_forged_state_and_wrong_paths_then_accepts_one_code() {
        let loopback = Loopback::bind(0, "/callback", false).unwrap();
        let port = loopback.port;
        let client = std::thread::spawn(move || {
            assert!(callback(port, "/favicon.ico").starts_with("HTTP/1.1 404"));
            assert!(callback(port, "/callback?state=forged&code=evil").starts_with("HTTP/1.1 404"));
            assert!(callback(port, "/other?state=good&code=evil").starts_with("HTTP/1.1 404"));
            let reply = callback(port, "/callback?state=good&code=4%2Fabc");
            assert!(reply.starts_with("HTTP/1.1 200"));
            assert!(reply.contains("Cuenta autorizada"));
            assert!(!reply.contains("4/abc"));
        });
        let cancel = AtomicBool::new(false);
        match loopback
            .wait("good", Duration::from_secs(10), &cancel)
            .unwrap()
        {
            Callback::Code(code) => assert_eq!(code.expose_str(), "4/abc"),
            Callback::Denied(_) => panic!("expected a code"),
        }
        client.join().unwrap();
    }
    #[test]
    fn loopback_reports_denial_cancel_and_timeout() {
        let loopback = Loopback::bind(0, "/", false).unwrap();
        let port = loopback.port;
        let client = std::thread::spawn(move || callback(port, "/?error=access_denied&state=s"));
        let cancel = AtomicBool::new(false);
        match loopback
            .wait("s", Duration::from_secs(10), &cancel)
            .unwrap()
        {
            Callback::Denied(error) => assert_eq!(error, "access_denied"),
            Callback::Code(_) => panic!("expected denial"),
        }
        client.join().unwrap();
        assert_eq!(
            loopback
                .wait("s", Duration::from_millis(120), &cancel)
                .err()
                .unwrap()
                .to_string(),
            "AUTHORIZATION_EXPIRED"
        );
        cancel.store(true, Ordering::Relaxed);
        assert_eq!(
            loopback
                .wait("s", Duration::from_secs(10), &cancel)
                .err()
                .unwrap()
                .to_string(),
            "CONNECT_CANCELLED"
        );
    }
}
