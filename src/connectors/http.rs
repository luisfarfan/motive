//! HTTPS transport for connector workers. One blocking request at a time, on a
//! worker thread, through the native NSURLSession bridge (system trust store,
//! no cookies, redirects refused). Requests and responses may carry tokens:
//! neither type implements Debug, and both wipe their buffers when dropped.
use super::vault::wipe;
use serde_json::Value;
use std::ffi::{CString, c_char};

const TIMEOUT_SECONDS: f64 = 20.0;

pub struct Request {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}
impl Request {
    pub fn get(url: String) -> Self {
        Self {
            method: "GET",
            url,
            headers: vec![("Accept".into(), "application/json".into())],
            body: Vec::new(),
        }
    }
    /// `application/x-www-form-urlencoded`, the encoding every token endpoint here documents.
    pub fn form(url: String, fields: &[(&str, &str)]) -> Self {
        let mut request = Self::get(url);
        request.method = "POST";
        request.body = form_encode(fields).into_bytes();
        request.headers.push((
            "Content-Type".into(),
            "application/x-www-form-urlencoded".into(),
        ));
        request
    }
    pub fn json(url: String, body: &Value) -> Self {
        let mut request = Self::get(url);
        request.method = "POST";
        request.body = body.to_string().into_bytes();
        request
            .headers
            .push(("Content-Type".into(), "application/json".into()));
        request
    }
    pub fn header(mut self, name: &str, value: String) -> Self {
        self.headers.push((name.into(), value));
        self
    }
    pub fn bearer(self, token: &str) -> Self {
        self.header("Authorization", format!("Bearer {token}"))
    }
}
impl Drop for Request {
    fn drop(&mut self) {
        wipe(&mut self.body);
        for (_, value) in &mut self.headers {
            // SAFETY: zero bytes are valid UTF-8.
            wipe(unsafe { value.as_mut_vec() });
        }
    }
}

pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}
impl Response {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
    /// Parsed JSON, or Null for an empty or non-JSON body. Callers read named
    /// fields only; the value itself must never be logged or returned.
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}
impl Drop for Response {
    fn drop(&mut self) {
        wipe(&mut self.body);
    }
}

pub trait Http: Send + Sync {
    /// Err carries a fixed code only (`CONNECTOR_NETWORK_UNAVAILABLE`, ...),
    /// never a URL, header or body.
    fn send(&self, request: Request) -> anyhow::Result<Response>;
}

unsafe extern "C" {
    fn motive_connector_http(
        method: *const c_char,
        url: *const c_char,
        headers: *const c_char,
        body: *const u8,
        body_length: usize,
        timeout_seconds: f64,
        status: *mut i32,
        response: *mut *mut u8,
        response_length: *mut usize,
    ) -> i32;
    fn motive_connector_buffer_free(bytes: *mut u8, length: usize);
}

/// Production transport. `allow_loopback_http` is true only for an owner
/// configured stand-in on 127.0.0.1; everything else must be https.
pub struct NativeHttp {
    pub allow_loopback_http: bool,
}
impl Http for NativeHttp {
    fn send(&self, request: Request) -> anyhow::Result<Response> {
        anyhow::ensure!(
            url_allowed(&request.url, self.allow_loopback_http),
            "CONNECTOR_URL_REJECTED"
        );
        let mut headers = String::new();
        for (name, value) in &request.headers {
            anyhow::ensure!(
                !name.contains([':', '\n', '\r']) && !value.contains(['\n', '\r']),
                "CONNECTOR_REQUEST_INVALID"
            );
            headers.push_str(name);
            headers.push_str(": ");
            headers.push_str(value);
            headers.push('\n');
        }
        let method = CString::new(request.method)?;
        let url = CString::new(request.url.as_str())
            .map_err(|_| anyhow::anyhow!("CONNECTOR_REQUEST_INVALID"))?;
        let mut headers = CString::new(headers)
            .map_err(|_| anyhow::anyhow!("CONNECTOR_REQUEST_INVALID"))?
            .into_bytes_with_nul();
        let (mut status, mut bytes, mut length) = (0i32, std::ptr::null_mut(), 0usize);
        let code = unsafe {
            motive_connector_http(
                method.as_ptr(),
                url.as_ptr(),
                headers.as_ptr().cast(),
                request.body.as_ptr(),
                request.body.len(),
                TIMEOUT_SECONDS,
                &mut status,
                &mut bytes,
                &mut length,
            )
        };
        wipe(&mut headers);
        anyhow::ensure!(
            code == 0,
            "{}",
            match code {
                2 => "CONNECTOR_NETWORK_TIMEOUT",
                3 => "CONNECTOR_RESPONSE_TOO_LARGE",
                4 => "CONNECTOR_REQUEST_INVALID",
                _ => "CONNECTOR_NETWORK_UNAVAILABLE",
            }
        );
        let body = if bytes.is_null() {
            Vec::new()
        } else {
            let copy = unsafe { std::slice::from_raw_parts(bytes, length) }.to_vec();
            unsafe { motive_connector_buffer_free(bytes, length) };
            copy
        };
        Ok(Response {
            status: u16::try_from(status).unwrap_or(0),
            body,
        })
    }
}

/// https anywhere; plain http only to a literal 127.0.0.1 stand-in when the
/// owner's local configuration asked for one. No userinfo, no fragments.
pub fn url_allowed(url: &str, allow_loopback_http: bool) -> bool {
    if url.len() > 4096 || !url.is_ascii() || url.bytes().any(|b| b <= b' ' || b == b'#') {
        return false;
    }
    let rest = if let Some(rest) = url.strip_prefix("https://") {
        rest
    } else if let Some(rest) = url.strip_prefix("http://") {
        if !allow_loopback_http {
            return false;
        }
        let authority = rest.split(['/', '?']).next().unwrap_or("");
        return loopback_authority(authority);
    } else {
        return false;
    };
    let authority = rest.split(['/', '?']).next().unwrap_or("");
    !authority.is_empty() && !authority.contains('@')
}
fn loopback_authority(authority: &str) -> bool {
    authority
        .strip_prefix("127.0.0.1:")
        .is_some_and(|port| port.parse::<u16>().is_ok_and(|p| p != 0))
}
/// A stand-in base accepted from local configuration: `http://127.0.0.1:PORT`.
pub fn loopback_base(url: &str) -> bool {
    url.strip_prefix("http://").is_some_and(loopback_authority)
}

pub fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}
pub fn percent_decode(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}
pub fn form_encode(fields: &[(&str, &str)]) -> String {
    fields
        .iter()
        .map(|(name, value)| format!("{}={}", percent_encode(name), percent_encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}
pub fn form_decode(body: &str) -> Vec<(String, String)> {
    body.split('&')
        .filter(|pair| !pair.is_empty())
        .filter_map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            Some((percent_decode(name)?, percent_decode(value)?))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_https_or_an_explicit_loopback_stand_in_is_reachable() {
        for url in [
            "https://id.twitch.tv/oauth2/device",
            "https://api.kick.com/public/v1/channels?x=1",
        ] {
            assert!(url_allowed(url, false), "{url}");
        }
        for url in [
            "http://id.twitch.tv/oauth2/device",
            "http://127.0.0.1:8080/token",
            "ftp://example.com",
            "https://user:pw@example.com/",
            "https://",
            "https://example.com/#frag",
            "https://exa mple.com/",
        ] {
            assert!(!url_allowed(url, false), "{url}");
        }
        assert!(url_allowed("http://127.0.0.1:8080/token", true));
        for url in [
            "http://localhost:8080/token",
            "http://127.0.0.1/token",
            "http://127.0.0.1:0/token",
            "http://127.0.0.1.evil.example:80/",
            "http://192.168.1.2:8080/",
            "http://127.0.0.1:8080@evil.example/",
        ] {
            assert!(!url_allowed(url, true), "{url}");
        }
        assert!(loopback_base("http://127.0.0.1:4000"));
        assert!(!loopback_base("http://127.0.0.1:4000/x"));
        assert!(!loopback_base("https://127.0.0.1:4000"));
    }
    #[test]
    fn form_encoding_roundtrips_reserved_characters() {
        let encoded = form_encode(&[
            ("scope", "a:b c"),
            ("redirect_uri", "http://127.0.0.1:1/x?y=1&z"),
        ]);
        assert_eq!(
            encoded,
            "scope=a%3Ab%20c&redirect_uri=http%3A%2F%2F127.0.0.1%3A1%2Fx%3Fy%3D1%26z"
        );
        assert_eq!(
            form_decode(&encoded),
            vec![
                ("scope".to_owned(), "a:b c".to_owned()),
                (
                    "redirect_uri".to_owned(),
                    "http://127.0.0.1:1/x?y=1&z".to_owned()
                )
            ]
        );
        assert!(percent_decode("%zz").is_none());
    }
}
