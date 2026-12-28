//! Local stand-ins for the three platforms, written from their official
//! documentation (links in each connector file). They listen on 127.0.0.1,
//! issue fake tokens and keys, and enforce what the documentation says the
//! real service enforces: exact redirect URIs, PKCE S256, single-use device
//! codes and refresh tokens, required headers and documented error bodies.
//! They are evidence about this client's requests, not about the platforms.
use super::{
    http::{form_decode, form_encode},
    oauth::pkce_challenge,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

#[derive(Clone, Debug)]
pub struct Recorded {
    pub method: String,
    pub path: String,
    pub query: Vec<(String, String)>,
    pub headers: BTreeMap<String, String>,
    pub body: String,
}
impl Recorded {
    pub fn form(&self) -> BTreeMap<String, String> {
        form_decode(&self.body).into_iter().collect()
    }
    pub fn param(&self, name: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }
}
pub struct Reply {
    pub status: u16,
    pub location: Option<String>,
    pub body: String,
}
impl Reply {
    pub fn json(status: u16, body: Value) -> Self {
        Self {
            status,
            location: None,
            body: body.to_string(),
        }
    }
    pub fn empty(status: u16) -> Self {
        Self {
            status,
            location: None,
            body: String::new(),
        }
    }
    pub fn redirect(location: String) -> Self {
        Self {
            status: 302,
            location: Some(location),
            body: String::new(),
        }
    }
}
pub trait Service: Send + Sync + 'static {
    fn handle(&self, request: &Recorded) -> Reply;
}

pub struct StandIn {
    pub base: String,
    pub log: Arc<Mutex<Vec<Recorded>>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl StandIn {
    pub fn start(service: Arc<dyn Service>) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let log = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (thread_log, thread_stop) = (log.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            while !thread_stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let (service, log) = (service.clone(), thread_log.clone());
                        std::thread::spawn(move || serve(stream, &*service, &log));
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(5)),
                }
            }
        });
        Self {
            base,
            log,
            stop,
            thread: Some(thread),
        }
    }
    pub fn requests(&self, path: &str) -> Vec<Recorded> {
        self.log
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.path == path)
            .cloned()
            .collect()
    }
    /// Every byte this client sent, for asserting what never leaves it.
    pub fn transcript(&self) -> String {
        format!("{:?}", self.log.lock().unwrap())
    }
}
impl Drop for StandIn {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn read_request(stream: &mut TcpStream) -> Option<Recorded> {
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(index) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            break index + 4;
        }
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return None,
            Ok(n) => buffer.extend_from_slice(&chunk[..n]),
        }
    };
    let head = String::from_utf8_lossy(&buffer[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, target) = (first.next()?.to_owned(), first.next()?.to_owned());
    let headers: BTreeMap<String, String> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    let length: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    while buffer.len() < head_end + length {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return None,
            Ok(n) => buffer.extend_from_slice(&chunk[..n]),
        }
    }
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    Some(Recorded {
        method,
        path: path.to_owned(),
        query: form_decode(query),
        headers,
        body: String::from_utf8_lossy(&buffer[head_end..head_end + length]).into_owned(),
    })
}
fn serve(mut stream: TcpStream, service: &dyn Service, log: &Mutex<Vec<Recorded>>) {
    let Some(request) = read_request(&mut stream) else {
        return;
    };
    log.lock().unwrap().push(request.clone());
    let reply = service.handle(&request);
    let location = reply
        .location
        .map(|l| format!("Location: {l}\r\n"))
        .unwrap_or_default();
    let _ = write!(
        stream,
        "HTTP/1.1 {} X\r\nContent-Type: application/json\r\n{location}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
        reply.status,
        reply.body.len(),
        reply.body
    );
    let _ = stream.flush();
}

/// What the owner's browser does: one GET, returning status, Location and body.
/// It never follows a redirect by itself, so a test sees each hop.
pub fn browser_get(url: &str) -> (u16, Option<String>, String) {
    let rest = url.strip_prefix("http://").expect("loopback http url");
    let (authority, target) = match rest.find('/') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, "/"),
    };
    let port: u16 = authority.rsplit_once(':').unwrap().1.parse().unwrap();
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).expect("browser connect");
    write!(
        stream,
        "GET {target} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut reply = String::new();
    let _ = stream.read_to_string(&mut reply);
    let status = reply
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let location = reply
        .lines()
        .find_map(|line| line.strip_prefix("Location: "))
        .map(str::to_owned);
    let body = reply
        .split_once("\r\n\r\n")
        .map_or("", |(_, b)| b)
        .to_owned();
    (status, location, body)
}

fn bearer(request: &Recorded) -> Option<&str> {
    request.header("authorization")?.strip_prefix("Bearer ")
}

// ---------------------------------------------------------------- Twitch

pub const TWITCH_CLIENT: &str = "twitchstandinclientid000000000";
pub const TWITCH_USER: &str = "141981764";
pub const TWITCH_KEY: &str = "live_141981764_AbCdEfGhIjKlMnOpQrStUv";
const TWITCH_SCOPE: &str = "channel:read:stream_key";

#[derive(Default)]
pub struct TwitchState {
    pub base: String,
    pub approved: bool,
    pub device_used: bool,
    pub generation: u32,
    pub access_valid: bool,
    pub refresh_valid: bool,
    pub revoked: Vec<String>,
    pub key_forbidden: bool,
    pub stream_key: Option<String>,
    pub ingest_template: Option<String>,
}
#[derive(Default)]
pub struct Twitch(pub Mutex<TwitchState>);
impl Twitch {
    fn tokens(state: &mut TwitchState) -> Reply {
        state.generation += 1;
        state.access_valid = true;
        state.refresh_valid = true;
        Reply::json(
            200,
            json!({"access_token":format!("tw-access-{}",state.generation),
                "refresh_token":format!("tw-refresh-{}",state.generation),
                "expires_in":14400,"scope":[TWITCH_SCOPE],"token_type":"bearer"}),
        )
    }
    fn access_ok(state: &TwitchState, token: Option<&str>) -> bool {
        state.access_valid && token == Some(&format!("tw-access-{}", state.generation))
    }
}
impl Service for Twitch {
    fn handle(&self, request: &Recorded) -> Reply {
        let mut state = self.0.lock().unwrap();
        let form = request.form();
        let field = |name: &str| form.get(name).map(String::as_str);
        match (request.method.as_str(), request.path.as_str()) {
            ("POST", "/oauth2/device") => {
                if field("client_id") != Some(TWITCH_CLIENT) {
                    return Reply::json(400, json!({"status":400,"message":"invalid client"}));
                }
                if field("scopes") != Some(TWITCH_SCOPE) || form.contains_key("client_secret") {
                    return Reply::json(400, json!({"status":400,"message":"invalid scopes"}));
                }
                Reply::json(
                    200,
                    json!({"device_code":"tw-device-code-secret","expires_in":1800,"interval":5,
                        "user_code":"ABCDEFGH",
                        "verification_uri":format!("{}/activate?public=true&device-code=ABCDEFGH",state.base)}),
                )
            }
            ("POST", "/oauth2/token") => match field("grant_type") {
                Some("urn:ietf:params:oauth:grant-type:device_code") => {
                    if field("client_id") != Some(TWITCH_CLIENT)
                        || field("device_code") != Some("tw-device-code-secret")
                        || state.device_used
                    {
                        return Reply::json(
                            400,
                            json!({"status":400,"message":"invalid device code"}),
                        );
                    }
                    if !state.approved {
                        return Reply::json(
                            400,
                            json!({"status":400,"message":"authorization_pending"}),
                        );
                    }
                    state.device_used = true;
                    Self::tokens(&mut state)
                }
                Some("refresh_token") => {
                    // Public client: no secret, and each refresh token works once.
                    if form.contains_key("client_secret")
                        || field("client_id") != Some(TWITCH_CLIENT)
                        || !state.refresh_valid
                        || field("refresh_token")
                            != Some(&format!("tw-refresh-{}", state.generation))
                    {
                        return Reply::json(
                            400,
                            json!({"error":"Bad Request","status":400,"message":"Invalid refresh token"}),
                        );
                    }
                    Self::tokens(&mut state)
                }
                _ => Reply::json(
                    400,
                    json!({"status":400,"message":"unsupported grant type"}),
                ),
            },
            ("GET", "/oauth2/validate") => {
                let token = request
                    .header("authorization")
                    .and_then(|h| h.strip_prefix("OAuth "));
                if !Self::access_ok(&state, token) {
                    return Reply::json(
                        401,
                        json!({"status":401,"message":"invalid access token"}),
                    );
                }
                Reply::json(
                    200,
                    json!({"client_id":TWITCH_CLIENT,"login":"motive_tester","scopes":[TWITCH_SCOPE],
                        "user_id":TWITCH_USER,"expires_in":14000}),
                )
            }
            ("GET", "/helix/users") | ("GET", "/helix/streams/key") => {
                if request.header("client-id") != Some(TWITCH_CLIENT)
                    || !Self::access_ok(&state, bearer(request))
                {
                    return Reply::json(
                        401,
                        json!({"error":"Unauthorized","status":401,"message":"Invalid OAuth token"}),
                    );
                }
                if request.path == "/helix/users" {
                    return Reply::json(
                        200,
                        json!({"data":[{"id":TWITCH_USER,"login":"motive_tester","display_name":"Motive_Tester",
                            "type":"","broadcaster_type":"","description":"","profile_image_url":"",
                            "offline_image_url":"","created_at":"2020-01-01T00:00:00Z"}]}),
                    );
                }
                if request.param("broadcaster_id") != Some(TWITCH_USER) {
                    return Reply::json(
                        400,
                        json!({"error":"Bad Request","status":400,"message":"The broadcaster_id query parameter is required."}),
                    );
                }
                if state.key_forbidden {
                    return Reply::json(
                        403,
                        json!({"error":"Forbidden","status":403,"message":"forbidden"}),
                    );
                }
                Reply::json(
                    200,
                    json!({"data":[{"stream_key":state.stream_key.as_deref().unwrap_or(TWITCH_KEY)}]}),
                )
            }
            ("GET", "/ingests") => Reply::json(
                200,
                json!({"ingests":[
                    {"_id":24,"availability":1.0,"default":true,"name":"US West: San Francisco, CA",
                     "url_template":"rtmp://sfo.contribute.live-video.net/app/{stream_key}",
                     "url_template_secure":state.ingest_template.clone().unwrap_or_else(
                        || "rtmps://sfo.contribute.live-video.net/app/{stream_key}".into()),
                     "priority":0},
                    {"_id":25,"availability":1.0,"default":false,"name":"US West: Oregon",
                     "url_template":"rtmp://usw20.contribute.live-video.net/app/{stream_key}",
                     "url_template_secure":"rtmps://usw20.contribute.live-video.net/app/{stream_key}",
                     "priority":1}]}),
            ),
            ("POST", "/oauth2/revoke") => {
                if field("client_id") != Some(TWITCH_CLIENT) {
                    return Reply::json(
                        404,
                        json!({"status":404,"message":"client does not exist"}),
                    );
                }
                let token = field("token").unwrap_or("").to_owned();
                if !Self::access_ok(&state, Some(&token)) {
                    return Reply::json(400, json!({"status":400,"message":"Invalid token"}));
                }
                state.access_valid = false;
                state.refresh_valid = false;
                state.revoked.push(token);
                Reply::empty(200)
            }
            _ => Reply::json(404, json!({"status":404,"message":"not found"})),
        }
    }
}

// --------------------------------------------------------- Google / YouTube

pub const GOOGLE_CLIENT: &str = "1234567890-standin.apps.googleusercontent.com";
pub const GOOGLE_SECRET: &str = "GOCSPX-standin-desktop-secret";
pub const YOUTUBE_KEY: &str = "abcd-efgh-ijkl-mnop-qrst";
const YOUTUBE_SCOPE: &str = "https://www.googleapis.com/auth/youtube";

#[derive(Default)]
pub struct GoogleState {
    pub require_secret: bool,
    pub deny: bool,
    pub live_disabled: bool,
    pub no_channel: bool,
    pub code: Option<(String, String, String)>, // code, redirect_uri, challenge
    pub generation: u32,
    pub access_valid: bool,
    pub refresh_valid: bool,
    pub streams: Vec<Value>,
    pub broadcasts: Vec<Value>,
    pub bound: Vec<(String, String)>,
    pub revoked: Vec<String>,
}
#[derive(Default)]
pub struct Google(pub Mutex<GoogleState>);
impl Google {
    fn error(status: u16, reason: &str) -> Reply {
        Reply::json(
            status,
            json!({"error":{"code":status,"message":reason,
                "errors":[{"domain":"youtube.liveStream","reason":reason,"message":reason}]}}),
        )
    }
    fn authorized(state: &GoogleState, request: &Recorded) -> bool {
        state.access_valid && bearer(request) == Some(&format!("yt-access-{}", state.generation))
    }
}
impl Service for Google {
    fn handle(&self, request: &Recorded) -> Reply {
        let mut state = self.0.lock().unwrap();
        let form = request.form();
        let field = |name: &str| form.get(name).map(String::as_str);
        match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/o/oauth2/v2/auth") => {
                let redirect = request.param("redirect_uri").unwrap_or("");
                let port_ok = redirect
                    .strip_prefix("http://127.0.0.1:")
                    .is_some_and(|p| p.parse::<u16>().is_ok());
                if request.param("client_id") != Some(GOOGLE_CLIENT)
                    || !port_ok
                    || request.param("response_type") != Some("code")
                    || request.param("scope") != Some(YOUTUBE_SCOPE)
                    || request.param("code_challenge_method") != Some("S256")
                    || request
                        .param("code_challenge")
                        .is_none_or(|c| c.len() != 43)
                {
                    return Reply::json(400, json!({"error":"redirect_uri_mismatch"}));
                }
                let state_param = request.param("state").unwrap_or("");
                if state.deny {
                    return Reply::redirect(format!(
                        "{redirect}/?{}",
                        form_encode(&[("error", "access_denied"), ("state", state_param)])
                    ));
                }
                let code = "4/yt-authorization-code".to_owned();
                state.code = Some((
                    code.clone(),
                    redirect.to_owned(),
                    request.param("code_challenge").unwrap().to_owned(),
                ));
                Reply::redirect(format!(
                    "{redirect}/?{}",
                    form_encode(&[
                        ("state", state_param),
                        ("code", &code),
                        ("scope", YOUTUBE_SCOPE)
                    ])
                ))
            }
            ("POST", "/token") => {
                if field("client_id") != Some(GOOGLE_CLIENT)
                    || (state.require_secret && field("client_secret") != Some(GOOGLE_SECRET))
                {
                    return Reply::json(401, json!({"error":"invalid_client"}));
                }
                match field("grant_type") {
                    Some("authorization_code") => {
                        let Some((code, redirect, challenge)) = state.code.take() else {
                            return Reply::json(400, json!({"error":"invalid_grant"}));
                        };
                        if field("code") != Some(&code)
                            || field("redirect_uri") != Some(&redirect)
                            || field("code_verifier").map(pkce_challenge) != Some(challenge)
                        {
                            return Reply::json(400, json!({"error":"invalid_grant"}));
                        }
                        state.generation += 1;
                        state.access_valid = true;
                        state.refresh_valid = true;
                        Reply::json(
                            200,
                            json!({"access_token":format!("yt-access-{}",state.generation),"expires_in":3599,
                                "refresh_token":"yt-refresh-1","scope":YOUTUBE_SCOPE,"token_type":"Bearer"}),
                        )
                    }
                    Some("refresh_token") => {
                        if !state.refresh_valid || field("refresh_token") != Some("yt-refresh-1") {
                            return Reply::json(400, json!({"error":"invalid_grant"}));
                        }
                        state.generation += 1;
                        state.access_valid = true;
                        // Google keeps the refresh token: none in this reply.
                        Reply::json(
                            200,
                            json!({"access_token":format!("yt-access-{}",state.generation),"expires_in":3599,
                                "scope":YOUTUBE_SCOPE,"token_type":"Bearer"}),
                        )
                    }
                    _ => Reply::json(400, json!({"error":"unsupported_grant_type"})),
                }
            }
            ("POST", "/revoke") => {
                let token = field("token")
                    .or_else(|| request.param("token"))
                    .unwrap_or("")
                    .to_owned();
                if token.is_empty() {
                    return Reply::json(400, json!({"error":"invalid_request"}));
                }
                state.access_valid = false;
                state.refresh_valid = false;
                state.revoked.push(token);
                Reply::empty(200)
            }
            _ if request.path.starts_with("/youtube/v3/") && !Self::authorized(&state, request) => {
                Reply::json(
                    401,
                    json!({"error":{"code":401,"status":"UNAUTHENTICATED","errors":[{"reason":"authError"}]}}),
                )
            }
            ("GET", "/youtube/v3/channels") => {
                if request.param("mine") != Some("true") || request.param("part") != Some("snippet")
                {
                    return Self::error(400, "missingRequiredParameter");
                }
                let items = if state.no_channel {
                    json!([])
                } else {
                    json!([{"kind":"youtube#channel","id":"UCmotiveStandIn000000000",
                        "snippet":{"title":"Canal Motive","customUrl":"@canalmotive"}}])
                };
                Reply::json(
                    200,
                    json!({"kind":"youtube#channelListResponse","items":items}),
                )
            }
            ("GET", "/youtube/v3/liveStreams") => {
                if request.param("mine") != Some("true") {
                    return Self::error(400, "missingRequiredParameter");
                }
                Reply::json(
                    200,
                    json!({"kind":"youtube#liveStreamListResponse","items":state.streams}),
                )
            }
            ("POST", "/youtube/v3/liveStreams") => {
                if state.live_disabled {
                    return Self::error(403, "liveStreamingNotEnabled");
                }
                let body: Value = serde_json::from_str(&request.body).unwrap_or(Value::Null);
                let cdn = &body["cdn"];
                let variable = |name: &str| cdn[name] == "variable";
                if body["snippet"]["title"].as_str().is_none_or(str::is_empty)
                    || cdn["ingestionType"] != "rtmp"
                    || cdn["resolution"].as_str().is_none()
                    || cdn["frameRate"].as_str().is_none()
                    || variable("resolution") != variable("frameRate")
                    || request.header("content-type") != Some("application/json")
                {
                    return Self::error(400, "invalidValue");
                }
                let stream = json!({"kind":"youtube#liveStream","id":format!("yt-stream-{}",state.streams.len()+1),
                    "snippet":{"title":body["snippet"]["title"],"isDefaultStream":false},
                    "cdn":{"ingestionType":"rtmp","resolution":"variable","frameRate":"variable",
                        "ingestionInfo":{"streamName":YOUTUBE_KEY,
                            "ingestionAddress":"rtmp://a.rtmp.youtube.com/live2",
                            "backupIngestionAddress":"rtmp://b.rtmp.youtube.com/live2?backup=1",
                            "rtmpsIngestionAddress":"rtmps://a.rtmps.youtube.com/live2",
                            "rtmpsBackupIngestionAddress":"rtmps://b.rtmps.youtube.com/live2?backup=1"}},
                    "contentDetails":{"isReusable":true}});
                state.streams.push(stream.clone());
                Reply::json(200, stream)
            }
            ("POST", "/youtube/v3/liveBroadcasts") => {
                if state.live_disabled {
                    return Self::error(403, "liveStreamingNotEnabled");
                }
                let body: Value = serde_json::from_str(&request.body).unwrap_or(Value::Null);
                let start = body["snippet"]["scheduledStartTime"].as_str().unwrap_or("");
                if body["snippet"]["title"].as_str().is_none_or(str::is_empty) {
                    return Self::error(400, "titleRequired");
                }
                if start.len() != 20 || !start.ends_with('Z') || start.as_bytes()[10] != b'T' {
                    return Self::error(400, "invalidScheduledStartTime");
                }
                if !["private", "unlisted", "public"]
                    .contains(&body["status"]["privacyStatus"].as_str().unwrap_or(""))
                {
                    return Self::error(400, "privacyStatusRequired");
                }
                let mut broadcast = body.clone();
                broadcast["id"] = json!(format!("yt-broadcast-{}", state.broadcasts.len() + 1));
                broadcast["kind"] = json!("youtube#liveBroadcast");
                state.broadcasts.push(broadcast.clone());
                Reply::json(200, broadcast)
            }
            ("POST", "/youtube/v3/liveBroadcasts/bind") => {
                let (Some(id), Some(stream)) = (request.param("id"), request.param("streamId"))
                else {
                    return Self::error(400, "idRequired");
                };
                if !request.body.is_empty() {
                    return Self::error(400, "invalidValue");
                }
                if !state.broadcasts.iter().any(|b| b["id"] == id) {
                    return Self::error(404, "liveBroadcastNotFound");
                }
                if !state.streams.iter().any(|s| s["id"] == stream) {
                    return Self::error(404, "liveStreamNotFound");
                }
                state.bound.push((id.to_owned(), stream.to_owned()));
                Reply::json(
                    200,
                    json!({"id":id,"contentDetails":{"boundStreamId":stream}}),
                )
            }
            _ => Reply::json(404, json!({"error":{"code":404}})),
        }
    }
}

// ------------------------------------------------------------------ Kick

pub const KICK_CLIENT: &str = "01KICKSTANDINCLIENT0000000";
pub const KICK_SECRET: &str = "kick-standin-client-secret-0123456789abcdef";
pub const KICK_KEY: &str = "sk_us-west-2_AbCdEf123456_GhIjKlMnOpQrStUvWxYz";
const KICK_SCOPES: &str = "user:read channel:read streamkey:read";

#[derive(Default)]
pub struct KickState {
    pub registered_redirect: String,
    pub code: Option<(String, String)>, // code, challenge
    pub generation: u32,
    pub access_valid: bool,
    pub refresh_valid: bool,
    pub hide_key: bool,
    pub stream_url: Option<String>,
    pub revoked: Vec<String>,
}
#[derive(Default)]
pub struct Kick(pub Mutex<KickState>);
impl Kick {
    fn tokens(state: &mut KickState) -> Reply {
        state.generation += 1;
        state.access_valid = true;
        state.refresh_valid = true;
        Reply::json(
            200,
            json!({"access_token":format!("kick-access-{}",state.generation),"token_type":"Bearer",
                "refresh_token":format!("kick-refresh-{}",state.generation),"expires_in":7200,
                "scope":KICK_SCOPES}),
        )
    }
}
impl Service for Kick {
    fn handle(&self, request: &Recorded) -> Reply {
        let mut state = self.0.lock().unwrap();
        let form = request.form();
        let field = |name: &str| form.get(name).map(String::as_str);
        let authorized = |state: &KickState| {
            state.access_valid
                && bearer(request) == Some(&format!("kick-access-{}", state.generation))
        };
        match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/oauth/authorize") => {
                // Kick documents an exact redirect URI match.
                if request.param("client_id") != Some(KICK_CLIENT)
                    || request.param("redirect_uri") != Some(&state.registered_redirect)
                    || request.param("response_type") != Some("code")
                    || request.param("scope") != Some(KICK_SCOPES)
                    || request.param("code_challenge_method") != Some("S256")
                    || request.param("state").is_none_or(str::is_empty)
                {
                    return Reply::json(400, json!({"error":"invalid_request"}));
                }
                let code = "kick-authorization-code".to_owned();
                state.code = Some((
                    code.clone(),
                    request.param("code_challenge").unwrap_or("").to_owned(),
                ));
                Reply::redirect(format!(
                    "{}?{}",
                    state.registered_redirect,
                    form_encode(&[("code", &code), ("state", request.param("state").unwrap())])
                ))
            }
            ("POST", "/oauth/token") => {
                if field("client_id") != Some(KICK_CLIENT)
                    || field("client_secret") != Some(KICK_SECRET)
                {
                    return Reply::json(401, json!({"error":"invalid_client"}));
                }
                match field("grant_type") {
                    Some("authorization_code") => {
                        let Some((code, challenge)) = state.code.take() else {
                            return Reply::json(400, json!({"error":"invalid_grant"}));
                        };
                        if field("code") != Some(&code)
                            || field("redirect_uri") != Some(&state.registered_redirect)
                            || field("code_verifier").map(pkce_challenge) != Some(challenge)
                        {
                            return Reply::json(400, json!({"error":"invalid_grant"}));
                        }
                        Self::tokens(&mut state)
                    }
                    Some("refresh_token") => {
                        if !state.refresh_valid
                            || field("refresh_token")
                                != Some(&format!("kick-refresh-{}", state.generation))
                        {
                            return Reply::json(400, json!({"error":"invalid_grant"}));
                        }
                        Self::tokens(&mut state)
                    }
                    _ => Reply::json(400, json!({"error":"unsupported_grant_type"})),
                }
            }
            ("POST", "/oauth/revoke") => {
                // Basic base64(client_id:client_secret), per the documentation.
                let expected = "Basic MDFLSUNLU1RBTkRJTkNMSUVOVDAwMDAwMDA6a2ljay1zdGFuZGluLWNsaWVudC1zZWNyZXQtMDEyMzQ1Njc4OWFiY2RlZg==";
                if request.header("authorization") != Some(expected) {
                    return Reply::json(400, json!({"error":"invalid_client"}));
                }
                let Some(token) = field("token") else {
                    return Reply::json(400, json!({"error":"invalid_request"}));
                };
                state.revoked.push(token.to_owned());
                state.access_valid = false;
                state.refresh_valid = false;
                Reply::empty(200)
            }
            ("GET", "/public/v1/users") | ("GET", "/public/v1/channels") if !authorized(&state) => {
                Reply::json(401, json!({"data":{},"message":"Unauthorized"}))
            }
            ("GET", "/public/v1/users") => Reply::json(
                200,
                json!({"data":[{"user_id":123456,"name":"MotiveTester","email":"","profile_picture":""}],
                    "message":"OK"}),
            ),
            ("GET", "/public/v1/channels") => Reply::json(
                200,
                json!({"data":[{"broadcaster_user_id":123456,"slug":"motivetester","stream_title":"",
                    "channel_description":"","category":{"id":1,"name":"Just Chatting","thumbnail":""},
                    "stream":{"url":state.stream_url.clone().unwrap_or_else(
                            || "rtmps://fa723fc1b171.global-contribute.live-video.net".into()),
                        "key":if state.hide_key {""} else {KICK_KEY},
                        "is_live":false,"is_mature":false,"language":"es","start_time":"",
                        "thumbnail":"","viewer_count":0,"custom_tags":[]}}],
                    "message":"OK"}),
            ),
            _ => Reply::json(404, json!({"message":"Not Found"})),
        }
    }
}
