//! End to end against the local stand-ins: connect, refresh, fetch key,
//! create destination and disconnect, through the production transport
//! (NSURLSession), the real private stores and the real destination registry.
//! Only the vault is in memory: this Mac has no signing identity for Keychain.
use super::{
    standins::{self, StandIn, browser_get},
    store::{Config, EndpointOverride, Files, PlatformConfig},
    vault::memory::MemoryVault,
    *,
};
use crate::core::destinations::{ApprovalState, DestinationRegistry, DestinationStore};
use std::{os::unix::fs::PermissionsExt, path::PathBuf, sync::atomic::AtomicU64, time::Instant};

static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(1);

struct Rig {
    directory: PathBuf,
    state: State,
    vault: Arc<MemoryVault>,
    registry: DestinationRegistry,
    /// Stands for the owner refusing the draft (for example OUTPUT_BUSY).
    refuse_adoption: Option<&'static str>,
}
impl Drop for Rig {
    fn drop(&mut self) {
        self.state.cancel_all();
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}
impl Rig {
    fn new(
        platform: Platform,
        base: &str,
        client_id: Option<&str>,
        redirect_port: Option<u16>,
    ) -> Self {
        let directory = std::env::temp_dir().join(format!(
            "motive-connectors-{}-{}",
            std::process::id(),
            NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed)
        ));
        store::private_directory(&directory).unwrap();
        let mut config = Config::default();
        config.platforms.insert(
            platform,
            PlatformConfig {
                client_id: client_id.map(str::to_owned),
                client_secret_ref: None,
                redirect_port,
                endpoints: Some(EndpointOverride {
                    auth: base.into(),
                    token: base.into(),
                    api: base.into(),
                    ingest: base.into(),
                }),
            },
        );
        Files::new(&directory).save_config(&config).unwrap();
        let vault = Arc::new(MemoryVault::default());
        let state = State::new(
            &directory,
            Services {
                vault: vault.clone(),
                min_poll: Duration::from_millis(20),
                authorization_timeout: Some(Duration::from_secs(20)),
            },
        );
        assert!(state.load_error.is_none());
        Self {
            directory,
            state,
            vault,
            registry: DestinationRegistry::new(DestinationStore::default()).unwrap(),
            refuse_adoption: None,
        }
    }
    fn platform(&self, platform: Platform) -> Value {
        self.state.status()["platforms"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["platform"] == platform.name())
            .unwrap()
            .clone()
    }
    /// The owner heartbeat: settle finished jobs exactly as Production does.
    fn tick(&mut self) {
        for (platform, work, result) in self.state.poll() {
            let adoption = match &result {
                Ok(Outcome::Synced { spec, .. }) => Some(match self.refuse_adoption {
                    Some(code) => Err(anyhow::anyhow!(code)),
                    None => self.registry.upsert_local(spec.clone()),
                }),
                _ => None,
            };
            let _ = self.state.settle(platform, &work, result, adoption);
        }
    }
    fn until(&mut self, platform: Platform, done: impl Fn(&Value) -> bool) -> Value {
        let start = Instant::now();
        loop {
            self.tick();
            let status = self.platform(platform);
            if done(&status) {
                return status;
            }
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "timed out: {status}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    fn finish(&mut self, platform: Platform) -> Value {
        self.until(platform, |status| status["job"].is_null())
    }
    fn run(&mut self, platform: Platform, work: Work) -> Value {
        self.state.start(platform, work).unwrap();
        self.finish(platform)
    }
    fn tokens(&self, platform: Platform) -> String {
        let account = self.state.account(platform).unwrap();
        let (binding, secret) = self.vault.inspect(&account.token_ref).unwrap();
        assert_eq!(binding, account.token_binding());
        secret
    }
    /// Everything an agent or a reader of the private files could see.
    fn observable(&self) -> String {
        let mut text = self.state.status().to_string();
        for name in ["config.json", "accounts.json"] {
            let path = self.directory.join(name);
            if let Ok(bytes) = std::fs::read(&path) {
                assert_eq!(
                    std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                    0o600
                );
                text.push_str(&String::from_utf8_lossy(&bytes));
            }
        }
        text.push_str(&serde_json::to_string(&self.registry.list()).unwrap());
        text
    }
    fn assert_no_secret(&self, secrets: &[&str]) {
        let observable = self.observable();
        for secret in secrets {
            assert!(!observable.contains(secret), "leaked {secret}");
        }
    }
}
fn error_code_of(status: &Value) -> &str {
    status["last"]["error"]["code"].as_str().unwrap_or("")
}
fn free_port() -> u16 {
    std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn twitch() -> (Arc<standins::Twitch>, StandIn) {
    let service = Arc::new(standins::Twitch::default());
    let server = StandIn::start(service.clone());
    service.0.lock().unwrap().base = server.base.clone();
    (service, server)
}
fn connect_twitch(rig: &mut Rig, service: &standins::Twitch) {
    rig.state.start(Platform::Twitch, Work::Connect).unwrap();
    rig.until(Platform::Twitch, |s| !s["job"]["authorization"].is_null());
    service.0.lock().unwrap().approved = true;
    let status = rig.finish(Platform::Twitch);
    assert_eq!(status["last"]["ok"], true, "{status}");
}

#[test]
fn twitch_connect_fetch_key_refresh_and_disconnect_end_to_end() {
    let (service, server) = twitch();
    let mut rig = Rig::new(Platform::Twitch, &server.base, None, None);
    // Nothing starts without the owner's Client ID.
    assert_eq!(
        rig.platform(Platform::Twitch)["missing"],
        json!(["client_id"])
    );
    assert_eq!(
        rig.state
            .start(Platform::Twitch, Work::Connect)
            .unwrap_err()
            .to_string(),
        "CLIENT_ID_MISSING"
    );
    assert_eq!(
        rig.state
            .configure(Platform::Twitch, Some("bad id!".into()))
            .unwrap_err()
            .to_string(),
        "INVALID_CLIENT_ID"
    );
    rig.state
        .configure(Platform::Twitch, Some(standins::TWITCH_CLIENT.into()))
        .unwrap();
    assert_eq!(rig.platform(Platform::Twitch)["missing"], json!([]));
    assert_eq!(rig.platform(Platform::Twitch)["test_endpoints"], true);

    // Device code flow: the owner sees a code and a URL, never the device code.
    rig.state.start(Platform::Twitch, Work::Connect).unwrap();
    assert_eq!(
        rig.state
            .start(Platform::Twitch, Work::Sync)
            .unwrap_err()
            .to_string(),
        "CONNECTOR_BUSY"
    );
    let pending = rig.until(Platform::Twitch, |s| !s["job"]["authorization"].is_null());
    assert_eq!(pending["job"]["kind"], "connect");
    assert_eq!(pending["job"]["phase"], "awaiting_user");
    assert_eq!(pending["job"]["authorization"]["user_code"], "ABCDEFGH");
    assert_eq!(
        pending["job"]["authorization"]["browser_url"],
        format!("{}/activate?public=true&device-code=ABCDEFGH", server.base)
    );
    // It keeps polling while Twitch answers authorization_pending.
    let start = Instant::now();
    while server.requests("/oauth2/token").len() < 3 {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(10));
    }
    rig.tick();
    assert!(rig.state.account(Platform::Twitch).is_none());
    service.0.lock().unwrap().approved = true;
    let connected = rig.finish(Platform::Twitch);
    assert_eq!(connected["last"]["ok"], true, "{connected}");
    assert_eq!(connected["account"]["account_id"], standins::TWITCH_USER);
    assert_eq!(connected["account"]["login"], "motive_tester");
    assert_eq!(connected["account"]["display_name"], "Motive_Tester");
    assert_eq!(
        connected["account"]["scopes"],
        json!(["channel:read:stream_key"])
    );
    assert_eq!(connected["account"]["destination_id"], Value::Null);
    assert!(rig.tokens(Platform::Twitch).contains("tw-access-1"));
    assert!(rig.tokens(Platform::Twitch).contains("tw-refresh-1"));
    assert_eq!(
        rig.state
            .start(Platform::Twitch, Work::Connect)
            .unwrap_err()
            .to_string(),
        "ACCOUNT_ALREADY_CONNECTED"
    );
    assert_eq!(
        rig.state
            .configure(Platform::Twitch, None)
            .unwrap_err()
            .to_string(),
        "DISCONNECT_FIRST"
    );

    // Fetch ingest + key through the API and create a draft destination.
    let synced = rig.run(Platform::Twitch, Work::Sync);
    assert_eq!(synced["last"]["ok"], true, "{synced}");
    assert_eq!(synced["last"]["detail"]["approval"], "draft");
    assert_eq!(synced["account"]["destination_id"], "twitch-motive_tester");
    let listed = rig.registry.list();
    assert_eq!(listed.len(), 1);
    let destination = &listed[0].destination;
    assert_eq!(destination.id, "twitch-motive_tester");
    assert_eq!(destination.name, "Twitch · Motive_Tester");
    assert_eq!(
        destination.server_url(),
        "rtmps://sfo.contribute.live-video.net:443/app"
    );
    assert_eq!(listed[0].approval, ApprovalState::Draft);
    assert!(rig.registry.selected().is_none());
    let first_key = destination.credential_ref.clone().unwrap();
    assert_eq!(
        rig.vault.inspect(&first_key).unwrap(),
        (
            destination.credential_binding().unwrap(),
            standins::TWITCH_KEY.to_owned()
        )
    );
    // The stream key is write-only for Rust: the vault's reader refuses it.
    assert!(
        rig.vault
            .load_token(&first_key, &destination.credential_binding().unwrap())
            .is_err()
    );
    // The public ingest API gets no token and no Client-Id.
    let ingest = &server.requests("/ingests")[0];
    assert!(ingest.header("authorization").is_none() && ingest.header("client-id").is_none());
    let key_request = &server.requests("/helix/streams/key")[0];
    assert_eq!(
        key_request.param("broadcaster_id"),
        Some(standins::TWITCH_USER)
    );
    assert_eq!(
        key_request.header("client-id"),
        Some(standins::TWITCH_CLIENT)
    );

    // The owner approves locally; a later sync puts the destination back in draft.
    let review = rig.registry.review_local("twitch-motive_tester").unwrap();
    rig.registry.approve_local(review).unwrap();
    rig.registry
        .select_approved("twitch-motive_tester")
        .unwrap();

    // Access token rejected with 401: one single-use refresh, then the retry.
    service.0.lock().unwrap().access_valid = false;
    let resynced = rig.run(Platform::Twitch, Work::Sync);
    assert_eq!(resynced["last"]["ok"], true, "{resynced}");
    assert!(rig.tokens(Platform::Twitch).contains("tw-access-2"));
    assert!(rig.tokens(Platform::Twitch).contains("tw-refresh-2"));
    assert!(!rig.tokens(Platform::Twitch).contains("tw-refresh-1"));
    let listed = rig.registry.list();
    let second_key = listed[0].destination.credential_ref.clone().unwrap();
    assert_ne!(first_key, second_key);
    assert!(
        rig.vault.inspect(&first_key).is_none(),
        "superseded key removed"
    );
    assert!(rig.vault.inspect(&second_key).is_some());
    assert_eq!(listed[0].approval, ApprovalState::Draft);
    assert!(rig.registry.selected().is_none());

    // Explicit refresh rotates again and is persisted before use.
    let refreshed = rig.run(Platform::Twitch, Work::Refresh);
    assert_eq!(refreshed["last"]["ok"], true, "{refreshed}");
    assert!(rig.tokens(Platform::Twitch).contains("tw-refresh-3"));
    assert!(refreshed["account"]["access_expires_at"].as_u64().unwrap() > now_unix() + 14_000);

    rig.assert_no_secret(&[
        "tw-access",
        "tw-refresh",
        "tw-device-code-secret",
        standins::TWITCH_KEY,
    ]);
    // A public client never sends a secret.
    assert!(!server.transcript().contains("client_secret"));

    // Disconnect revokes at Twitch and removes the tokens; the destination stays.
    let token_ref = rig
        .state
        .account(Platform::Twitch)
        .unwrap()
        .token_ref
        .clone();
    let disconnected = rig.run(Platform::Twitch, Work::Disconnect);
    assert_eq!(disconnected["last"]["ok"], true, "{disconnected}");
    assert_eq!(disconnected["last"]["detail"]["revoked_at_platform"], true);
    assert_eq!(disconnected["account"], Value::Null);
    assert_eq!(service.0.lock().unwrap().revoked, ["tw-access-3"]);
    assert!(rig.vault.inspect(&token_ref).is_none());
    assert_eq!(rig.vault.references(), [second_key.clone()]);
    assert_eq!(rig.registry.list().len(), 1);
    assert!(
        Files::new(&rig.directory)
            .load_accounts()
            .unwrap()
            .accounts
            .is_empty()
    );
    assert_eq!(
        rig.state
            .start(Platform::Twitch, Work::Sync)
            .unwrap_err()
            .to_string(),
        "ACCOUNT_NOT_CONNECTED"
    );
}

#[test]
fn twitch_cancel_wrong_client_and_revoked_refresh_fail_closed() {
    let (service, server) = twitch();
    let mut rig = Rig::new(Platform::Twitch, &server.base, Some("wrongclientid"), None);
    let refused = rig.run(Platform::Twitch, Work::Connect);
    assert_eq!(error_code_of(&refused), "TWITCH_DEVICE_REFUSED");
    assert!(
        refused["last"]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Public")
    );

    rig.state
        .configure(Platform::Twitch, Some(standins::TWITCH_CLIENT.into()))
        .unwrap();
    rig.state.start(Platform::Twitch, Work::Connect).unwrap();
    rig.until(Platform::Twitch, |s| !s["job"]["authorization"].is_null());
    rig.state.cancel(Platform::Twitch).unwrap();
    let cancelled = rig.finish(Platform::Twitch);
    assert_eq!(error_code_of(&cancelled), "CONNECT_CANCELLED");
    assert!(cancelled["account"].is_null());
    assert!(rig.vault.references().is_empty());
    assert_eq!(
        rig.state.cancel(Platform::Twitch).unwrap_err().to_string(),
        "CONNECTOR_IDLE"
    );

    // The cancelled device code was never redeemed; connect again with it approved.
    connect_twitch(&mut rig, &service);
    // Reopening restores metadata only, with no job and nothing selected.
    let reopened = State::new(
        &rig.directory,
        Services {
            vault: rig.vault.clone(),
            min_poll: Duration::from_millis(20),
            authorization_timeout: None,
        },
    );
    assert_eq!(
        reopened.account(Platform::Twitch),
        rig.state.account(Platform::Twitch)
    );
    assert!(!reopened.busy());

    // Refresh token revoked or older than 30 days: the account needs reconnecting.
    {
        let mut state = service.0.lock().unwrap();
        state.access_valid = false;
        state.refresh_valid = false;
    }
    let failed = rig.run(Platform::Twitch, Work::Sync);
    assert_eq!(error_code_of(&failed), "TOKEN_REVOKED");
    assert_eq!(failed["account"]["needs_reconnect"], true);
    assert!(rig.registry.list().is_empty());
    assert!(rig.vault.references().iter().all(|r| r.starts_with("ct_")));
    // Disconnect still clears the tokens when the platform cannot be reached at all.
    drop(server);
    let disconnected = rig.run(Platform::Twitch, Work::Disconnect);
    assert_eq!(disconnected["last"]["detail"]["revoked_at_platform"], false);
    assert!(rig.vault.references().is_empty());
    assert!(disconnected["account"].is_null());
}

#[test]
fn a_grant_the_keychain_refuses_is_revoked_and_leaves_no_account() {
    // An unsigned copy: Twitch grants the token but the Keychain will not keep it.
    let (service, server) = twitch();
    let mut rig = Rig::new(
        Platform::Twitch,
        &server.base,
        Some(standins::TWITCH_CLIENT),
        None,
    );
    rig.vault.fail_store.store(true, Ordering::Relaxed);
    rig.state.start(Platform::Twitch, Work::Connect).unwrap();
    rig.until(Platform::Twitch, |s| !s["job"]["authorization"].is_null());
    service.0.lock().unwrap().approved = true;
    let refused = rig.finish(Platform::Twitch);
    assert_eq!(
        error_code_of(&refused),
        "CREDENTIAL_SIGNED_IDENTITY_REQUIRED"
    );
    assert!(refused["account"].is_null());
    assert!(rig.vault.references().is_empty());
    assert_eq!(service.0.lock().unwrap().revoked.len(), 1);
    assert_eq!(server.requests("/oauth2/revoke").len(), 1);
    rig.assert_no_secret(&["tw-access", "tw-refresh"]);
}

#[test]
fn twitch_rejects_foreign_ingest_bad_keys_and_refused_drafts_without_leaving_keys() {
    let (service, server) = twitch();
    let mut rig = Rig::new(
        Platform::Twitch,
        &server.base,
        Some(standins::TWITCH_CLIENT),
        None,
    );
    connect_twitch(&mut rig, &service);
    let only_tokens = |rig: &Rig| rig.vault.references().iter().all(|r| r.starts_with("ct_"));

    service.0.lock().unwrap().ingest_template =
        Some("rtmps://ingest.attacker.example/app/{stream_key}".into());
    let foreign = rig.run(Platform::Twitch, Work::Sync);
    assert_eq!(error_code_of(&foreign), "INGEST_HOST_NOT_ALLOWED");
    assert!(rig.registry.list().is_empty() && only_tokens(&rig));
    service.0.lock().unwrap().ingest_template = None;

    // A key outside the secure sheet's policy is refused, not stored.
    service.0.lock().unwrap().stream_key = Some("live_1?sign=abc&expire=1".into());
    let bad_key = rig.run(Platform::Twitch, Work::Sync);
    assert_eq!(error_code_of(&bad_key), "STREAM_KEY_FORMAT_UNSUPPORTED");
    assert!(rig.registry.list().is_empty() && only_tokens(&rig));
    service.0.lock().unwrap().stream_key = None;

    service.0.lock().unwrap().key_forbidden = true;
    let forbidden = rig.run(Platform::Twitch, Work::Sync);
    assert_eq!(error_code_of(&forbidden), "TWITCH_STREAM_KEY_FORBIDDEN");
    service.0.lock().unwrap().key_forbidden = false;

    // The owner cannot take the draft right now: the fetched key is removed.
    rig.refuse_adoption = Some("OUTPUT_BUSY");
    let refused = rig.run(Platform::Twitch, Work::Sync);
    assert_eq!(error_code_of(&refused), "OUTPUT_BUSY");
    assert!(refused["account"]["destination_id"].is_null());
    assert!(rig.registry.list().is_empty() && only_tokens(&rig));

    // Keychain unavailable (unsigned copy): nothing half-created.
    rig.refuse_adoption = None;
    rig.vault.fail_store.store(true, Ordering::Relaxed);
    let unsigned = rig.run(Platform::Twitch, Work::Sync);
    assert_eq!(
        error_code_of(&unsigned),
        "CREDENTIAL_SIGNED_IDENTITY_REQUIRED"
    );
    assert!(rig.registry.list().is_empty());
    rig.assert_no_secret(&["tw-access", "tw-refresh", standins::TWITCH_KEY, "sign=abc"]);
}

fn google() -> (Arc<standins::Google>, StandIn) {
    let service = Arc::new(standins::Google::default());
    let server = StandIn::start(service.clone());
    (service, server)
}
/// The owner's browser: open the authorization URL, follow its redirect to Motive.
fn authorize_in_browser(rig: &mut Rig, platform: Platform) -> String {
    let pending = rig.until(platform, |s| !s["job"]["authorization"].is_null());
    assert!(pending["job"]["authorization"]["user_code"].is_null());
    let url = pending["job"]["authorization"]["browser_url"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, location, _) = browser_get(&url);
    assert_eq!(status, 302, "{url}");
    let (status, _, page) = browser_get(&location.unwrap().replace("localhost", "127.0.0.1"));
    assert_eq!(status, 200);
    page
}

#[test]
fn youtube_connect_stream_broadcast_refresh_and_disconnect_end_to_end() {
    let (service, server) = google();
    service.0.lock().unwrap().require_secret = true;
    let mut rig = Rig::new(
        Platform::Youtube,
        &server.base,
        Some(standins::GOOGLE_CLIENT),
        None,
    );
    assert_eq!(rig.platform(Platform::Youtube)["client_secret"], "optional");
    rig.state
        .set_client_secret_local(
            Platform::Youtube,
            Some(Secret::from_string(standins::GOOGLE_SECRET.into())),
        )
        .unwrap();
    assert_eq!(rig.platform(Platform::Youtube)["client_secret_set"], true);

    rig.state.start(Platform::Youtube, Work::Connect).unwrap();
    let page = authorize_in_browser(&mut rig, Platform::Youtube);
    assert!(page.contains("Cuenta autorizada"));
    let connected = rig.finish(Platform::Youtube);
    assert_eq!(connected["last"]["ok"], true, "{connected}");
    assert_eq!(
        connected["account"]["account_id"],
        "UCmotiveStandIn000000000"
    );
    assert_eq!(connected["account"]["display_name"], "Canal Motive");
    // PKCE S256 and the exact loopback redirect were verified by the stand-in.
    let authorize = &server.requests("/o/oauth2/v2/auth")[0];
    assert!(
        authorize
            .param("redirect_uri")
            .unwrap()
            .starts_with("http://127.0.0.1:")
    );
    let exchange = server.requests("/token")[0].form();
    assert_eq!(exchange["grant_type"], "authorization_code");
    assert_eq!(exchange["code_verifier"].len(), 64);
    assert_eq!(
        exchange["redirect_uri"],
        authorize.param("redirect_uri").unwrap()
    );

    // A broadcast needs Motive's stream first.
    let early = rig.run(
        Platform::Youtube,
        Work::Broadcast {
            title: "Directo".into(),
            privacy: "private".into(),
            made_for_kids: false,
        },
    );
    assert_eq!(error_code_of(&early), "SYNC_DESTINATION_FIRST");

    let synced = rig.run(Platform::Youtube, Work::Sync);
    assert_eq!(synced["last"]["ok"], true, "{synced}");
    let listed = rig.registry.list();
    let destination = &listed[0].destination;
    assert_eq!(destination.id, "youtube-canalmotive");
    assert_eq!(
        destination.server_url(),
        "rtmps://a.rtmps.youtube.com:443/live2"
    );
    assert_eq!(listed[0].approval, ApprovalState::Draft);
    let key = destination.credential_ref.clone().unwrap();
    assert_eq!(rig.vault.inspect(&key).unwrap().1, standins::YOUTUBE_KEY);
    let created: Value = serde_json::from_str(
        &server
            .requests("/youtube/v3/liveStreams")
            .iter()
            .find(|r| r.method == "POST")
            .unwrap()
            .body,
    )
    .unwrap();
    assert_eq!(
        created["cdn"],
        json!({"ingestionType":"rtmp","resolution":"variable","frameRate":"variable"})
    );

    // Syncing again reuses the stream called "Motive" instead of creating another.
    let again = rig.run(Platform::Youtube, Work::Sync);
    assert_eq!(again["last"]["ok"], true, "{again}");
    assert_eq!(service.0.lock().unwrap().streams.len(), 1);

    for (title, privacy, code) in [
        ("", "private", "INVALID_BROADCAST_TITLE"),
        ("Directo", "friends", "INVALID_BROADCAST_PRIVACY"),
        ("<b>Directo</b>", "private", "INVALID_BROADCAST_TITLE"),
    ] {
        assert_eq!(
            rig.state
                .start(
                    Platform::Youtube,
                    Work::Broadcast {
                        title: title.into(),
                        privacy: privacy.into(),
                        made_for_kids: false
                    }
                )
                .unwrap_err()
                .to_string(),
            code
        );
    }
    // Access token expired at Google: refresh keeps the same refresh token.
    service.0.lock().unwrap().access_valid = false;
    let prepared = rig.run(
        Platform::Youtube,
        Work::Broadcast {
            title: "Directo de prueba".into(),
            privacy: "private".into(),
            made_for_kids: false,
        },
    );
    assert_eq!(prepared["last"]["ok"], true, "{prepared}");
    assert_eq!(prepared["account"]["broadcast"]["id"], "yt-broadcast-1");
    assert_eq!(prepared["account"]["broadcast"]["privacy"], "private");
    {
        let state = service.0.lock().unwrap();
        assert_eq!(
            state.bound,
            [("yt-broadcast-1".to_owned(), "yt-stream-1".to_owned())]
        );
        let broadcast = &state.broadcasts[0];
        assert_eq!(
            broadcast["status"],
            json!({"privacyStatus":"private","selfDeclaredMadeForKids":false})
        );
        assert_eq!(broadcast["contentDetails"]["enableAutoStart"], true);
        assert_eq!(broadcast["contentDetails"]["enableAutoStop"], true);
    }
    assert!(rig.tokens(Platform::Youtube).contains("yt-access-2"));
    assert!(rig.tokens(Platform::Youtube).contains("yt-refresh-1"));
    assert!(
        server
            .requests("/token")
            .iter()
            .all(|r| r.form()["client_secret"] == standins::GOOGLE_SECRET)
    );

    rig.assert_no_secret(&[
        "yt-access",
        "yt-refresh",
        "yt-authorization-code",
        standins::YOUTUBE_KEY,
        standins::GOOGLE_SECRET,
    ]);
    // No token ever travels in a URL.
    assert!(server.log.lock().unwrap().iter().all(|r| {
        r.query
            .iter()
            .all(|(_, v)| !v.contains("yt-access") && !v.contains("yt-refresh"))
    }));

    let disconnected = rig.run(Platform::Youtube, Work::Disconnect);
    assert_eq!(disconnected["last"]["detail"]["revoked_at_platform"], true);
    assert_eq!(service.0.lock().unwrap().revoked, ["yt-refresh-1"]);
    // The owner's client secret and the destination's key remain; tokens are gone.
    assert_eq!(rig.vault.references().len(), 2);
    assert!(rig.state.account(Platform::Youtube).is_none());
}

#[test]
fn youtube_denial_missing_channel_and_disabled_live_are_reported_plainly() {
    let (service, server) = google();
    let mut rig = Rig::new(
        Platform::Youtube,
        &server.base,
        Some(standins::GOOGLE_CLIENT),
        None,
    );

    service.0.lock().unwrap().deny = true;
    rig.state.start(Platform::Youtube, Work::Connect).unwrap();
    let page = authorize_in_browser(&mut rig, Platform::Youtube);
    assert!(page.contains("no se completó"));
    assert_eq!(
        error_code_of(&rig.finish(Platform::Youtube)),
        "AUTHORIZATION_NOT_COMPLETED"
    );
    assert!(rig.vault.references().is_empty());

    {
        let mut state = service.0.lock().unwrap();
        state.deny = false;
        state.no_channel = true;
    }
    rig.state.start(Platform::Youtube, Work::Connect).unwrap();
    authorize_in_browser(&mut rig, Platform::Youtube);
    assert_eq!(
        error_code_of(&rig.finish(Platform::Youtube)),
        "YOUTUBE_CHANNEL_MISSING"
    );
    assert!(rig.vault.references().is_empty());

    {
        let mut state = service.0.lock().unwrap();
        state.no_channel = false;
        state.live_disabled = true;
    }
    rig.state.start(Platform::Youtube, Work::Connect).unwrap();
    authorize_in_browser(&mut rig, Platform::Youtube);
    assert_eq!(rig.finish(Platform::Youtube)["last"]["ok"], true);
    let disabled = rig.run(Platform::Youtube, Work::Sync);
    assert_eq!(error_code_of(&disabled), "YOUTUBE_LIVE_NOT_ENABLED");
    assert!(
        disabled["last"]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("YouTube Studio")
    );
    assert!(rig.registry.list().is_empty());

    // Refresh token expired (seven-day "Testing" limit): reconnect required.
    {
        let mut state = service.0.lock().unwrap();
        state.access_valid = false;
        state.refresh_valid = false;
    }
    let expired = rig.run(Platform::Youtube, Work::Refresh);
    assert_eq!(error_code_of(&expired), "TOKEN_REVOKED");
    assert_eq!(expired["account"]["needs_reconnect"], true);
}

#[test]
fn kick_connect_with_owner_secret_fetch_key_refresh_and_disconnect_end_to_end() {
    let service = Arc::new(standins::Kick::default());
    let server = StandIn::start(service.clone());
    let port = free_port();
    service.0.lock().unwrap().registered_redirect = kick::redirect_uri(port);
    let mut rig = Rig::new(
        Platform::Kick,
        &server.base,
        Some(standins::KICK_CLIENT),
        Some(port),
    );
    let status = rig.platform(Platform::Kick);
    assert_eq!(status["client_secret"], "required");
    assert_eq!(status["missing"], json!(["client_secret"]));
    assert_eq!(
        status["redirect_uri"],
        format!("http://localhost:{port}/callback")
    );
    assert_eq!(
        rig.state
            .start(Platform::Kick, Work::Connect)
            .unwrap_err()
            .to_string(),
        "CLIENT_SECRET_REQUIRED"
    );
    assert_eq!(
        rig.state
            .set_client_secret_local(
                Platform::Kick,
                Some(Secret::from_string("con espacio".into()))
            )
            .unwrap_err()
            .to_string(),
        "INVALID_CLIENT_SECRET"
    );
    rig.state
        .set_client_secret_local(
            Platform::Kick,
            Some(Secret::from_string(standins::KICK_SECRET.into())),
        )
        .unwrap();
    assert_eq!(rig.platform(Platform::Kick)["missing"], json!([]));

    rig.state.start(Platform::Kick, Work::Connect).unwrap();
    authorize_in_browser(&mut rig, Platform::Kick);
    let connected = rig.finish(Platform::Kick);
    assert_eq!(connected["last"]["ok"], true, "{connected}");
    assert_eq!(connected["account"]["account_id"], "123456");
    assert_eq!(connected["account"]["login"], "MotiveTester");

    let synced = rig.run(Platform::Kick, Work::Sync);
    assert_eq!(synced["last"]["ok"], true, "{synced}");
    let listed = rig.registry.list();
    let destination = &listed[0].destination;
    assert_eq!(destination.id, "kick-motivetester");
    assert_eq!(
        destination.server_url(),
        "rtmps://fa723fc1b171.global-contribute.live-video.net:443/app"
    );
    assert_eq!(listed[0].approval, ApprovalState::Draft);
    assert_eq!(
        rig.vault
            .inspect(destination.credential_ref.as_ref().unwrap())
            .unwrap()
            .1,
        standins::KICK_KEY
    );

    service.0.lock().unwrap().hide_key = true;
    assert_eq!(
        error_code_of(&rig.run(Platform::Kick, Work::Sync)),
        "STREAM_KEY_UNAVAILABLE"
    );
    service.0.lock().unwrap().hide_key = false;
    service.0.lock().unwrap().stream_url = Some("rtmp://insecure.live-video.net/app".into());
    assert_eq!(
        error_code_of(&rig.run(Platform::Kick, Work::Sync)),
        "INGEST_NOT_RTMPS"
    );
    service.0.lock().unwrap().stream_url = None;

    let refreshed = rig.run(Platform::Kick, Work::Refresh);
    assert_eq!(refreshed["last"]["ok"], true, "{refreshed}");
    assert!(rig.tokens(Platform::Kick).contains("kick-refresh-2"));

    rig.assert_no_secret(&[
        "kick-access",
        "kick-refresh",
        standins::KICK_KEY,
        standins::KICK_SECRET,
    ]);
    let disconnected = rig.run(Platform::Kick, Work::Disconnect);
    assert_eq!(disconnected["last"]["detail"]["revoked_at_platform"], true);
    assert_eq!(service.0.lock().unwrap().revoked, ["kick-refresh-2"]);

    // Removing the secret also removes its Keychain item.
    rig.state
        .set_client_secret_local(Platform::Kick, None)
        .unwrap();
    assert_eq!(rig.platform(Platform::Kick)["client_secret_set"], false);
    assert!(rig.vault.references().iter().all(|r| r.starts_with("kc_")));
}

#[test]
fn tiktok_is_manual_only_and_says_so() {
    let (_, server) = twitch();
    let mut rig = Rig::new(Platform::Twitch, &server.base, None, None);
    let tiktok = rig.platform(Platform::Tiktok);
    assert_eq!(tiktok["mode"], "manual");
    assert_eq!(tiktok["official_api"], false);
    assert!(
        tiktok["limits"]
            .as_str()
            .unwrap()
            .contains("no publica una API")
    );
    for work in [Work::Connect, Work::Sync, Work::Disconnect] {
        assert_eq!(
            rig.state
                .start(Platform::Tiktok, work)
                .unwrap_err()
                .to_string(),
            "PLATFORM_MANUAL_ONLY"
        );
    }
    assert_eq!(
        rig.state
            .configure(Platform::Tiktok, Some("abc".into()))
            .unwrap_err()
            .to_string(),
        "PLATFORM_MANUAL_ONLY"
    );
    assert_eq!(rig.state.status()["secrets_exposed"], false);
    assert_eq!(rig.state.status()["background_network"], false);
}

#[test]
fn ingest_addresses_must_be_rtmps_on_the_platforms_own_hosts() {
    let parsed = |platform, url| {
        parse_ingest(platform, url).map(|(host, port, application)| {
            format!("{}:{port}{}", host.as_str(), application.as_str())
        })
    };
    assert_eq!(
        parsed(
            Platform::Twitch,
            "rtmps://usw20.contribute.live-video.net/app/"
        )
        .unwrap(),
        "usw20.contribute.live-video.net:443/app"
    );
    assert_eq!(
        parsed(Platform::Youtube, "rtmps://a.rtmps.youtube.com:443/live2").unwrap(),
        "a.rtmps.youtube.com:443/live2"
    );
    assert_eq!(
        parsed(
            Platform::Kick,
            "rtmps://abc.global-contribute.live-video.net:443/app/"
        )
        .unwrap(),
        "abc.global-contribute.live-video.net:443/app"
    );
    for (platform, url, code) in [
        (
            Platform::Twitch,
            "rtmp://sfo.contribute.live-video.net/app",
            "INGEST_NOT_RTMPS",
        ),
        (
            Platform::Twitch,
            "rtmps://live-video.net.evil.example/app",
            "INGEST_HOST_NOT_ALLOWED",
        ),
        (
            Platform::Twitch,
            "rtmps://evil-live-video.net/app",
            "INGEST_HOST_NOT_ALLOWED",
        ),
        (
            Platform::Youtube,
            "rtmps://a.rtmps.youtube.com/live2?backup=1",
            "INGEST_ADDRESS_INVALID",
        ),
        (
            Platform::Youtube,
            "rtmps://user@a.rtmps.youtube.com/live2",
            "INGEST_ADDRESS_INVALID",
        ),
        (
            Platform::Youtube,
            "rtmps://a.rtmps.youtube.com:0/live2",
            "INGEST_ADDRESS_INVALID",
        ),
        (
            Platform::Youtube,
            "rtmps://a.rtmps.youtube.com",
            "INGEST_ADDRESS_INVALID",
        ),
        (
            Platform::Kick,
            "rtmps://127.0.0.1/app",
            "INGEST_HOST_NOT_ALLOWED",
        ),
        (
            Platform::Tiktok,
            "rtmps://push.tiktokcdn.com/stage",
            "INGEST_HOST_NOT_ALLOWED",
        ),
    ] {
        assert_eq!(
            parsed(platform, url).unwrap_err().to_string(),
            code,
            "{url}"
        );
    }
    assert_eq!(
        destination_id(Platform::Twitch, "Motive_Tester"),
        "twitch-motive_tester"
    );
    assert_eq!(
        destination_id(Platform::Youtube, "@Canal Ñandú!"),
        "youtube-canal--and"
    );
    assert_eq!(destination_id(Platform::Kick, "!!!"), "kick-cuenta");
    assert!(destination_id(Platform::Youtube, &"a".repeat(90)).len() <= 48);
}

#[test]
fn private_stores_reject_secrets_foreign_endpoints_and_unknown_fields() {
    let (_, server) = twitch();
    let rig = Rig::new(
        Platform::Twitch,
        &server.base,
        Some(standins::TWITCH_CLIENT),
        None,
    );
    let files = Files::new(&rig.directory);
    let base: Value = serde_json::from_slice(&std::fs::read(&files.config).unwrap()).unwrap();
    let rejected = |value: Value| {
        std::fs::write(&files.config, serde_json::to_vec(&value).unwrap()).unwrap();
        let error = files.load_config().is_err();
        let reopened = State::new(
            &rig.directory,
            Services {
                vault: rig.vault.clone(),
                min_poll: Duration::from_secs(1),
                authorization_timeout: None,
            },
        );
        assert_eq!(
            reopened.status()["load_error"],
            "CONNECTOR_STORE_UNAVAILABLE"
        );
        error
    };
    // Only a loopback stand-in may replace the built-in https addresses.
    for endpoint in [
        "https://id.twitch.tv.evil.example",
        "http://192.168.1.10:8080",
        "http://localhost:8080",
        "http://127.0.0.1:8080/path",
    ] {
        let mut value = base.clone();
        value["platforms"]["twitch"]["endpoints"]["token"] = json!(endpoint);
        assert!(rejected(value), "{endpoint}");
    }
    for (field, invalid) in [
        ("client_secret", json!("plaintext")),
        ("client_secret_ref", json!("plaintext")),
        ("client_id", json!("with space")),
        ("redirect_port", json!(80)),
    ] {
        let mut value = base.clone();
        value["platforms"]["twitch"][field] = invalid;
        assert!(rejected(value), "{field}");
    }
    let mut manual = base.clone();
    manual["platforms"]["tiktok"] = json!({"client_id":"abc"});
    assert!(rejected(manual));
    let mut version = base.clone();
    version["version"] = json!(2);
    assert!(rejected(version));
    // A world-readable file is refused rather than trusted.
    std::fs::write(&files.config, serde_json::to_vec(&base).unwrap()).unwrap();
    assert!(files.load_config().is_ok());
    std::fs::set_permissions(&files.config, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(files.load_config().is_err());

    let account = json!({"platform":"twitch","account_id":"1","login":"a","display_name":"A",
        "client_id":"abc","scopes":[],"connected_at":1,"access_expires_at":2,"refreshed_at":1,
        "token_ref":"ct_12345678-1234-1234-1234-123456789abc","needs_reconnect":false,
        "destination":null,"stream_id":null,"broadcast":null});
    let parse = |value: &Value| {
        serde_json::from_value::<Accounts>(json!({"version":1,"accounts":[value]}))
            .map_err(anyhow::Error::from)
            .and_then(|a| a.validate())
    };
    assert!(parse(&account).is_ok());
    for (field, invalid) in [
        ("access_token", json!("secret")),
        (
            "token_ref",
            json!("kc_12345678-1234-1234-1234-123456789abc"),
        ),
        ("platform", json!("tiktok")),
    ] {
        let mut value = account.clone();
        value[field] = invalid;
        assert!(parse(&value).is_err(), "{field}");
    }
}

#[test]
fn commands_are_closed_and_carry_no_secret_or_endpoint_fields() {
    use crate::core::{Command, parse_command};
    let ok = |value: Value| parse_command(value).is_ok();
    assert!(matches!(
        parse_command(json!({"op":"connectors"})).unwrap(),
        Command::Connector(ConnectorCommand::Connectors)
    ));
    assert!(ok(
        json!({"op":"configure_connector","platform":"twitch","client_id":"abc"})
    ));
    assert!(ok(
        json!({"op":"configure_connector","platform":"twitch","client_id":null})
    ));
    assert!(ok(json!({"op":"connect_account","platform":"youtube"})));
    assert!(ok(
        json!({"op":"sync_connector_destination","platform":"kick"})
    ));
    assert!(ok(
        json!({"op":"prepare_connector_broadcast","platform":"youtube","title":"x","privacy":"private","made_for_kids":false})
    ));
    for rejected in [
        json!({"op":"configure_connector","platform":"twitch"}),
        json!({"op":"configure_connector","platform":"kick","client_id":"a","client_secret":"s"}),
        json!({"op":"configure_connector","platform":"twitch","client_id":"a","endpoints":{"token":"http://127.0.0.1:1"}}),
        json!({"op":"connect_account","platform":"facebook"}),
        json!({"op":"connect_account","platform":"twitch","confirm":true}),
        json!({"op":"sync_connector_destination","platform":"twitch","approve":true}),
        json!({"op":"sync_connector_destination","platform":"twitch","stream_key":"k"}),
        json!({"op":"prepare_connector_broadcast","platform":"youtube","title":"x","privacy":"private"}),
        json!({"op":"set_connector_client_secret","platform":"kick","secret":"s"}),
        json!({"op":"connector_token","platform":"twitch"}),
    ] {
        assert!(!ok(rejected.clone()), "{rejected}");
    }
    // MCP exposes exactly the same operations, none with a secret-bearing input.
    let tools = tools();
    let mut names: Vec<_> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "cancel_connector_job",
            "configure_connector",
            "connect_account",
            "connectors",
            "disconnect_account",
            "prepare_connector_broadcast",
            "refresh_connector",
            "sync_connector_destination"
        ]
    );
    for tool in &tools {
        let properties = tool["inputSchema"]["properties"].as_object().unwrap();
        for name in properties.keys() {
            assert!(
                !["secret", "token", "key", "password", "endpoint", "url"]
                    .iter()
                    .any(|word| name.contains(word)),
                "{name}"
            );
        }
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
    }
    assert!(is_query("connectors") && !is_query("connect_account"));
}
