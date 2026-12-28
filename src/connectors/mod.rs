//! H23 platform connectors: connect an account with the platform's official
//! OAuth flow, fetch its RTMPS ingest and stream key through the official API,
//! and turn that into an ordinary draft destination. See docs/h23-connectors.md.
//!
//! Boundaries this module keeps:
//! - Tokens, client secrets and stream keys exist only inside a worker thread
//!   and the Keychain. No Command, reply, status document, error or file here
//!   contains one; a stream key cannot be read back at all.
//! - A connector never approves, selects or starts a destination. What it
//!   creates is a draft the owner still reviews, and starting a stream keeps
//!   the local one-use approval of H14.
//! - Network activity happens only as the direct result of an owner or agent
//!   request; nothing refreshes or polls in the background.
pub mod http;
pub mod kick;
pub mod oauth;
#[cfg(test)]
pub mod standins;
pub mod store;
#[cfg(test)]
mod tests;
pub mod twitch;
pub mod vault;
pub mod youtube;

use crate::core::destinations::{
    ApplicationPath, DestinationHost, DestinationProtocol, DestinationSpec,
};
use http::{Http, NativeHttp};
use oauth::{Tokens, now_unix};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender, TryRecvError, channel},
    },
    time::Duration,
};
use store::{Account, Accounts, Config, EndpointOverride, Files, LinkedDestination};
use vault::{Secret, Vault, valid_stream_key};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    Twitch,
    Youtube,
    Kick,
    Tiktok,
}
impl Platform {
    pub const ALL: [Self; 4] = [Self::Twitch, Self::Youtube, Self::Kick, Self::Tiktok];
    pub fn name(self) -> &'static str {
        match self {
            Self::Twitch => "twitch",
            Self::Youtube => "youtube",
            Self::Kick => "kick",
            Self::Tiktok => "tiktok",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Twitch => "Twitch",
            Self::Youtube => "YouTube",
            Self::Kick => "Kick",
            Self::Tiktok => "TikTok",
        }
    }
    /// True when an official OAuth + API route exists for a local app.
    pub fn oauth(self) -> bool {
        self != Self::Tiktok
    }
    fn mode(self) -> &'static str {
        match self {
            Self::Twitch => "device_code",
            Self::Youtube | Self::Kick => "loopback_pkce",
            Self::Tiktok => "manual",
        }
    }
    fn client_secret(self) -> &'static str {
        match self {
            Self::Kick => "required",
            Self::Youtube => "optional",
            _ => "none",
        }
    }
    /// Hosts an ingest address from this platform's API may point at.
    fn ingest_suffixes(self) -> &'static [&'static str] {
        match self {
            Self::Twitch => &[".live-video.net", ".twitch.tv"],
            Self::Youtube => &[".youtube.com"],
            Self::Kick => &[".live-video.net", ".kick.com"],
            Self::Tiktok => &[],
        }
    }
    fn browser_suffixes(self) -> &'static [&'static str] {
        match self {
            Self::Twitch => &["twitch.tv"],
            Self::Youtube => &["accounts.google.com"],
            Self::Kick => &["id.kick.com"],
            Self::Tiktok => &[],
        }
    }
    fn register_url(self) -> &'static str {
        match self {
            Self::Twitch => "https://dev.twitch.tv/console/apps",
            Self::Youtube => "https://console.cloud.google.com/apis/credentials",
            Self::Kick => "https://kick.com/settings/developer",
            Self::Tiktok => "https://www.tiktok.com/live/producer",
        }
    }
    /// What the platform allows a local app with no server, in plain words.
    fn limits(self) -> &'static str {
        match self {
            Self::Twitch => {
                "Oficial y sin secreto: flujo de código de dispositivo para un cliente «Public». Twitch caduca el permiso a los 30 días sin renovarlo; entonces hay que volver a conectar."
            }
            Self::Youtube => {
                "Oficial: OAuth para apps de escritorio con PKCE y retorno a 127.0.0.1. Con la pantalla de consentimiento en «Testing», Google caduca el permiso a los 7 días y solo admite usuarios de prueba. El canal debe tener habilitadas las emisiones en directo."
            }
            Self::Kick => {
                "Oficial, pero Kick exige el «client secret» de tu propia app. Se guarda solo en el llavero de este Mac y nunca se incluye en Motive. La dirección de retorno debe coincidir exactamente con la registrada."
            }
            Self::Tiktok => {
                "TikTok no publica una API para obtener la clave de emisión desde una app local. Usa el flujo manual: copia la URL del servidor y la clave desde LIVE Producer y crea un destino RTMPS."
            }
        }
    }
}

pub struct Endpoints {
    pub auth: String,
    pub token: String,
    pub api: String,
    pub ingest: String,
    pub custom: bool,
    platform: Platform,
}
impl Endpoints {
    pub fn resolve(platform: Platform, custom: Option<&EndpointOverride>) -> Self {
        if let Some(custom) = custom {
            return Self {
                auth: custom.auth.clone(),
                token: custom.token.clone(),
                api: custom.api.clone(),
                ingest: custom.ingest.clone(),
                custom: true,
                platform,
            };
        }
        let (auth, token, api, ingest) = match platform {
            Platform::Twitch => (
                "https://id.twitch.tv",
                "https://id.twitch.tv",
                "https://api.twitch.tv",
                "https://ingest.twitch.tv",
            ),
            Platform::Youtube => (
                "https://accounts.google.com",
                "https://oauth2.googleapis.com",
                "https://youtube.googleapis.com",
                "",
            ),
            Platform::Kick => (
                "https://id.kick.com",
                "https://id.kick.com",
                "https://api.kick.com",
                "",
            ),
            Platform::Tiktok => ("", "", "", ""),
        };
        Self {
            auth: auth.into(),
            token: token.into(),
            api: api.into(),
            ingest: ingest.into(),
            custom: false,
            platform,
        }
    }
    /// A URL the owner's browser may be sent to: the platform's own https
    /// host, or the loopback stand-in when one is configured.
    pub fn browser_url_allowed(&self, url: &str) -> bool {
        if self.custom {
            return http::url_allowed(url, true) && url.starts_with("http://127.0.0.1:");
        }
        let Some(rest) = url.strip_prefix("https://") else {
            return false;
        };
        let host = rest.split(['/', '?', ':']).next().unwrap_or("");
        http::url_allowed(url, false)
            && self
                .platform
                .browser_suffixes()
                .iter()
                .any(|suffix| host == *suffix || host.ends_with(&format!(".{suffix}")))
    }
}

/// Everything a worker needs about the owner's registered application.
pub struct Client {
    pub client_id: String,
    pub client_secret: Option<Secret>,
    pub redirect_port: u16,
    pub endpoints: Endpoints,
}
impl Client {
    pub fn secret(&self) -> Option<&str> {
        self.client_secret
            .as_ref()
            .map(Secret::expose_str)
            .filter(|s| !s.is_empty())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PendingAuth {
    pub user_code: Option<String>,
    /// Where the owner authorises. Contains a PKCE challenge and state, never a token.
    pub browser_url: String,
    pub expires_at: u64,
}
pub struct Identity {
    pub account_id: String,
    pub login: String,
    pub display_name: String,
    pub scopes: Vec<String>,
}
pub struct Ingest {
    pub url: String,
    pub key: Secret,
    pub stream_id: Option<String>,
}

pub enum Event {
    Pending(PendingAuth),
    Finished(Result<Outcome, String>),
}
pub enum Outcome {
    Connected(Account),
    Refreshed(Account),
    Synced {
        account: Account,
        spec: DestinationSpec,
        replaced: Option<LinkedDestination>,
    },
    Broadcast(Account),
    Disconnected {
        revoked: bool,
    },
}

pub struct Ctx {
    pub http: Arc<dyn Http>,
    pub vault: Arc<dyn Vault>,
    pub cancel: Arc<AtomicBool>,
    pub events: Sender<Event>,
    /// One second in production; stand-in tests shorten it.
    pub min_poll: Duration,
    pub authorization_timeout: Option<Duration>,
}
impl Ctx {
    pub fn emit(&self, event: Event) {
        let _ = self.events.send(event);
    }
}

/// `rtmps://host[:port]/app[/]` from a platform API into validated pieces.
/// Anything that is not RTMPS to one of the platform's own ingest hosts fails.
pub fn parse_ingest(
    platform: Platform,
    url: &str,
) -> anyhow::Result<(DestinationHost, u16, ApplicationPath)> {
    let rest = url
        .strip_prefix("rtmps://")
        .ok_or_else(|| anyhow::anyhow!("INGEST_NOT_RTMPS"))?;
    let (authority, path) = match rest.find('/') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, ""),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (
            host,
            port.parse::<u16>()
                .ok()
                .filter(|p| *p != 0)
                .ok_or_else(|| anyhow::anyhow!("INGEST_ADDRESS_INVALID"))?,
        ),
        None => (authority, 443),
    };
    let host = DestinationHost::try_from(host.to_owned())
        .map_err(|_| anyhow::anyhow!("INGEST_ADDRESS_INVALID"))?;
    anyhow::ensure!(
        platform
            .ingest_suffixes()
            .iter()
            .any(|suffix| host.as_str().ends_with(suffix)),
        "INGEST_HOST_NOT_ALLOWED"
    );
    let path = path.trim_end_matches('/');
    // Kick documents `stream.url` without saying whether it carries the
    // application; its ingest is Amazon IVS, whose application is `/app`.
    let path = if path.is_empty() && platform == Platform::Kick {
        "/app"
    } else {
        path
    };
    let application = ApplicationPath::try_from(path.to_owned())
        .map_err(|_| anyhow::anyhow!("INGEST_ADDRESS_INVALID"))?;
    Ok((host, port, application))
}

/// Stable destination ID for a connected account: `twitch-<login>`.
pub fn destination_id(platform: Platform, login: &str) -> String {
    let slug: String = login
        .trim_start_matches('@')
        .chars()
        .map(|c| match c.to_ascii_lowercase() {
            c @ ('a'..='z' | '0'..='9' | '-' | '_') => c,
            _ => '-',
        })
        .collect();
    let slug = slug.trim_matches('-');
    let mut id = format!(
        "{}-{}",
        platform.name(),
        if slug.is_empty() { "cuenta" } else { slug }
    );
    id.truncate(48);
    id
}
fn destination_name(platform: Platform, display_name: &str) -> String {
    let clean: String = display_name
        .chars()
        .filter(|c| !c.is_control())
        .take(60)
        .collect();
    format!("{} · {}", platform.label(), clean.trim())
}

fn refresh(
    ctx: &Ctx,
    client: &Client,
    platform: Platform,
    tokens: &Tokens,
) -> anyhow::Result<Tokens> {
    match platform {
        Platform::Twitch => twitch::refresh(ctx, client, tokens),
        Platform::Youtube => youtube::refresh(ctx, client, tokens),
        Platform::Kick => kick::refresh(ctx, client, tokens),
        Platform::Tiktok => anyhow::bail!("PLATFORM_MANUAL_ONLY"),
    }
}
/// Refreshes at the platform and persists the new token set before returning
/// it: Twitch's public-client refresh tokens are single use.
fn renew(
    ctx: &Ctx,
    client: &Client,
    account: &mut Account,
    tokens: &Tokens,
) -> anyhow::Result<Tokens> {
    let next = refresh(ctx, client, account.platform, tokens)?;
    ctx.vault.replace_token(
        &account.token_ref,
        &account.token_binding(),
        &next.to_vault(),
    )?;
    account.access_expires_at = next.expires_at;
    account.refreshed_at = now_unix();
    if !next.scopes.is_empty() {
        account.scopes = next.scopes.clone();
    }
    Ok(next)
}
/// Runs `operation` with a usable access token: refreshes first when it is
/// about to expire, and once more if the platform answers 401.
fn authorized<T>(
    ctx: &Ctx,
    client: &Client,
    account: &mut Account,
    operation: impl Fn(&Tokens) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let stored = ctx
        .vault
        .load_token(&account.token_ref, &account.token_binding())?;
    let mut tokens = Tokens::from_vault(&stored)?;
    if tokens.expires_at <= now_unix() + 120 {
        tokens = renew(ctx, client, account, &tokens)?;
    }
    match operation(&tokens) {
        Err(error) if error.to_string() == "TOKEN_REJECTED" => {
            tokens = renew(ctx, client, account, &tokens)?;
            operation(&tokens)
        }
        other => other,
    }
}

#[derive(Clone, Debug)]
pub enum Work {
    Connect,
    Refresh,
    Sync,
    Broadcast {
        title: String,
        privacy: String,
        made_for_kids: bool,
    },
    Disconnect,
}
impl Work {
    fn name(&self) -> &'static str {
        match self {
            Self::Connect => "connect",
            Self::Refresh => "refresh",
            Self::Sync => "sync_destination",
            Self::Broadcast { .. } => "prepare_broadcast",
            Self::Disconnect => "disconnect",
        }
    }
}

fn revoke(ctx: &Ctx, client: &Client, platform: Platform, tokens: &Tokens) -> anyhow::Result<()> {
    match platform {
        Platform::Twitch => twitch::revoke(ctx, client, tokens),
        Platform::Youtube => youtube::revoke(ctx, client, tokens),
        Platform::Kick => kick::revoke(ctx, client, tokens),
        Platform::Tiktok => Ok(()),
    }
}

/// One job on its worker thread. Errors leave as fixed codes only.
fn run(
    ctx: &Ctx,
    client: &Client,
    platform: Platform,
    work: &Work,
    account: Option<Account>,
) -> anyhow::Result<Outcome> {
    let existing = || {
        account
            .clone()
            .ok_or_else(|| anyhow::anyhow!("ACCOUNT_NOT_CONNECTED"))
    };
    match work {
        Work::Connect => {
            let (identity, tokens) = match platform {
                Platform::Twitch => twitch::connect(ctx, client)?,
                Platform::Youtube => youtube::connect(ctx, client)?,
                Platform::Kick => kick::connect(ctx, client)?,
                Platform::Tiktok => anyhow::bail!("PLATFORM_MANUAL_ONLY"),
            };
            let now = now_unix();
            let mut account = Account {
                platform,
                account_id: identity.account_id,
                login: identity.login,
                display_name: identity.display_name,
                client_id: client.client_id.clone(),
                scopes: identity.scopes,
                connected_at: now,
                access_expires_at: tokens.expires_at,
                refreshed_at: now,
                token_ref: String::new(),
                needs_reconnect: false,
                destination: None,
                stream_id: None,
                broadcast: None,
            };
            // A grant Motive cannot keep must not stay alive at the platform.
            let abandon = |error: anyhow::Error| {
                let _ = revoke(ctx, client, platform, &tokens);
                error
            };
            account.token_ref = ctx
                .vault
                .store_token(&account.token_binding(), &tokens.to_vault())
                .map_err(abandon)?;
            if account.validate().is_err() {
                let _ = ctx
                    .vault
                    .delete(&account.token_ref, &account.token_binding());
                return Err(abandon(anyhow::anyhow!("ACCOUNT_IDENTITY_INVALID")));
            }
            Ok(Outcome::Connected(account))
        }
        Work::Refresh => {
            let mut account = existing()?;
            let stored = ctx
                .vault
                .load_token(&account.token_ref, &account.token_binding())?;
            renew(ctx, client, &mut account, &Tokens::from_vault(&stored)?)?;
            account.needs_reconnect = false;
            Ok(Outcome::Refreshed(account))
        }
        Work::Sync => {
            let mut account = existing()?;
            let id = account.account_id.clone();
            let ingest = authorized(ctx, client, &mut account, |tokens| match platform {
                Platform::Twitch => twitch::ingest(ctx, client, &id, tokens),
                Platform::Youtube => youtube::ingest(ctx, client, tokens),
                Platform::Kick => kick::ingest(ctx, client, tokens),
                Platform::Tiktok => anyhow::bail!("PLATFORM_MANUAL_ONLY"),
            })?;
            let (host, port, application) = parse_ingest(platform, &ingest.url)?;
            let mut spec = DestinationSpec {
                id: destination_id(platform, &account.login),
                name: destination_name(platform, &account.display_name),
                protocol: DestinationProtocol::Rtmps,
                host,
                port,
                application,
                credential_ref: None,
            };
            spec.validate()?;
            let binding = spec.credential_binding()?;
            anyhow::ensure!(
                valid_stream_key(ingest.key.expose()),
                "STREAM_KEY_FORMAT_UNSUPPORTED"
            );
            let reference = ctx.vault.store_stream_key(&binding, &ingest.key)?;
            spec.credential_ref = Some(reference.clone());
            let replaced = account.destination.replace(LinkedDestination {
                id: spec.id.clone(),
                credential_ref: reference,
                binding,
                synced_at: now_unix(),
            });
            if ingest.stream_id.is_some() {
                account.stream_id = ingest.stream_id;
            }
            Ok(Outcome::Synced {
                account,
                spec,
                replaced,
            })
        }
        Work::Broadcast {
            title,
            privacy,
            made_for_kids,
        } => {
            anyhow::ensure!(platform == Platform::Youtube, "BROADCAST_NOT_SUPPORTED");
            let mut account = existing()?;
            let stream_id = account
                .stream_id
                .clone()
                .ok_or_else(|| anyhow::anyhow!("SYNC_DESTINATION_FIRST"))?;
            let broadcast = authorized(ctx, client, &mut account, |tokens| {
                youtube::prepare_broadcast(
                    ctx,
                    client,
                    tokens,
                    &stream_id,
                    title,
                    privacy,
                    *made_for_kids,
                )
            })?;
            account.broadcast = Some(broadcast);
            Ok(Outcome::Broadcast(account))
        }
        Work::Disconnect => {
            let account = existing()?;
            let binding = account.token_binding();
            // Best effort: an unreachable platform must not keep tokens on disk.
            let revoked = ctx
                .vault
                .load_token(&account.token_ref, &binding)
                .and_then(|stored| Tokens::from_vault(&stored))
                .and_then(|tokens| revoke(ctx, client, platform, &tokens))
                .is_ok();
            match ctx.vault.delete(&account.token_ref, &binding) {
                Ok(()) => {}
                Err(error) if error.to_string() == "CONNECTOR_SECRET_MISSING" => {}
                Err(error) => return Err(error),
            }
            Ok(Outcome::Disconnected { revoked })
        }
    }
}

/// Spanish explanation for a code the UI and agents may see.
pub fn explain(code: &str) -> &'static str {
    match code {
        "CLIENT_ID_MISSING" => "Falta el Client ID de tu aplicación registrada en la plataforma.",
        "CLIENT_SECRET_REQUIRED" => {
            "Esta plataforma exige el «client secret» de tu aplicación. Guárdalo desde Motive; no viaja por CLI ni MCP."
        }
        "ACCOUNT_NOT_CONNECTED" => "No hay ninguna cuenta conectada en esta plataforma.",
        "ACCOUNT_ALREADY_CONNECTED" => {
            "Ya hay una cuenta conectada. Desconéctala antes de conectar otra."
        }
        "DISCONNECT_FIRST" => {
            "Desconecta la cuenta antes de cambiar la configuración de la aplicación."
        }
        "CONNECTOR_BUSY" => "Hay otra operación en curso para esta plataforma.",
        "PLATFORM_MANUAL_ONLY" => {
            "Esta plataforma no ofrece una API oficial para una app local; usa el flujo manual."
        }
        "CONNECT_CANCELLED" => "Conexión cancelada.",
        "AUTHORIZATION_EXPIRED" => {
            "El tiempo para autorizar terminó. Vuelve a iniciar la conexión."
        }
        "AUTHORIZATION_NOT_COMPLETED" => "La autorización no se completó en la plataforma.",
        "TWITCH_DEVICE_REFUSED" => {
            "Twitch rechazó el inicio. Revisa el Client ID y que la aplicación sea de tipo «Public»."
        }
        "TOKEN_EXCHANGE_REFUSED" => {
            "La plataforma rechazó el intercambio del código. Revisa Client ID, secreto y dirección de retorno."
        }
        "TOKEN_RESPONSE_INVALID" => {
            "La plataforma devolvió una respuesta de autorización incompleta."
        }
        "TOKEN_REVOKED" => "El permiso caducó o fue revocado. Vuelve a conectar la cuenta.",
        "TOKEN_REJECTED" => {
            "La plataforma rechazó el permiso guardado. Vuelve a conectar la cuenta."
        }
        "SCOPE_NOT_GRANTED" => {
            "La cuenta no concedió el permiso necesario para leer la clave de emisión."
        }
        "STREAM_KEY_UNAVAILABLE" => {
            "La plataforma no devolvió una clave de emisión para esta cuenta."
        }
        "STREAM_KEY_FORMAT_UNSUPPORTED" => {
            "La clave devuelta usa caracteres que Motive no admite en una clave RTMPS."
        }
        "TWITCH_STREAM_KEY_FORBIDDEN" => {
            "Twitch no permite leer la clave de esta cuenta; puede faltar un paso en su configuración."
        }
        "INGEST_NOT_RTMPS" | "INGEST_ADDRESS_INVALID" => {
            "La plataforma devolvió una dirección de ingesta que Motive no admite (solo RTMPS)."
        }
        "INGEST_HOST_NOT_ALLOWED" => {
            "La dirección de ingesta no pertenece a los servidores de la plataforma. No se creó ningún destino."
        }
        "YOUTUBE_CHANNEL_MISSING" => "Esta cuenta de Google no tiene un canal de YouTube.",
        "YOUTUBE_LIVE_NOT_ENABLED" => {
            "El canal no tiene habilitadas las emisiones en directo. Actívalas en YouTube Studio (puede tardar 24 horas)."
        }
        "YOUTUBE_LIVE_NOT_PERMITTED" => "YouTube no permite emitir en directo con este canal.",
        "YOUTUBE_QUOTA_EXCEEDED" => "Se agotó la cuota diaria de la API de YouTube de tu proyecto.",
        "INVALID_BROADCAST_TITLE" => "El título de la emisión no es válido (1 a 100 caracteres).",
        "INVALID_BROADCAST_PRIVACY" => "La privacidad debe ser private, unlisted o public.",
        "BROADCAST_NOT_SUPPORTED" => "Solo YouTube necesita preparar una emisión.",
        "SYNC_DESTINATION_FIRST" => "Crea primero el destino para que exista el flujo de YouTube.",
        "DESTINATION_ID_CONFLICT" => {
            "Ya existe un destino con ese ID que no pertenece a esta cuenta. Elimínalo o renómbralo."
        }
        "REDIRECT_PORT_UNAVAILABLE" => {
            "El puerto local de retorno está ocupado. Cierra lo que lo usa o cambia el puerto registrado."
        }
        "CREDENTIAL_SIGNED_IDENTITY_REQUIRED" => {
            "El llavero exige una copia de Motive firmada con identidad de equipo. Esta copia no lo está."
        }
        "CONNECTOR_KEYCHAIN_ACCESS_DENIED" | "CONNECTOR_KEYCHAIN_UNAVAILABLE" => {
            "No se pudo usar el llavero de macOS."
        }
        "CONNECTOR_SECRET_MISSING"
        | "CONNECTOR_SECRET_BINDING_MISMATCH"
        | "CONNECTOR_SECRET_INVALID" => {
            "El permiso guardado en el llavero no está disponible. Vuelve a conectar la cuenta."
        }
        "CONNECTOR_NETWORK_UNAVAILABLE" | "CONNECTOR_NETWORK_TIMEOUT" => {
            "No se pudo contactar con la plataforma. Revisa la conexión a Internet."
        }
        "CONNECTOR_STORE_UNAVAILABLE" | "CONNECTOR_STORE_WRITE_FAILED" => {
            "No se pudo leer o guardar la configuración privada de conectores."
        }
        "INVALID_CLIENT_ID" => {
            "El Client ID solo admite letras, números, guion, guion bajo y punto."
        }
        "INVALID_CLIENT_SECRET" => "El secreto no es válido (1 a 512 caracteres imprimibles).",
        "SHUTDOWN_PENDING" => "Motive se está cerrando.",
        _ => "La operación no se completó.",
    }
}

struct Job {
    work: Work,
    cancel: Arc<AtomicBool>,
    events: Receiver<Event>,
    pending: Option<PendingAuth>,
    started_at: u64,
}

/// Where workers get their transport and vault. Tests inject an in-memory
/// vault and short timings; the transport is always the production one.
pub struct Services {
    pub vault: Arc<dyn Vault>,
    pub min_poll: Duration,
    pub authorization_timeout: Option<Duration>,
}
impl Services {
    pub fn production() -> Self {
        Self {
            vault: Arc::new(vault::KeychainVault),
            min_poll: Duration::from_secs(1),
            authorization_timeout: None,
        }
    }
}

pub struct State {
    files: Files,
    pub(super) config: Config,
    pub(super) accounts: Accounts,
    load_error: Option<&'static str>,
    services: Services,
    jobs: BTreeMap<Platform, Job>,
    last: BTreeMap<Platform, Value>,
}
impl State {
    pub fn new(directory: &Path, services: Services) -> Self {
        let files = Files::new(directory);
        let loaded = store::private_directory(directory)
            .and_then(|()| Ok((files.load_config()?, files.load_accounts()?)));
        let load_error = loaded.as_ref().err().map(|_| "CONNECTOR_STORE_UNAVAILABLE");
        let (config, accounts) = loaded.unwrap_or_default();
        Self {
            files,
            config,
            accounts,
            load_error,
            services,
            jobs: BTreeMap::new(),
            last: BTreeMap::new(),
        }
    }
    fn available(&self) -> anyhow::Result<()> {
        anyhow::ensure!(self.load_error.is_none(), "CONNECTOR_STORE_UNAVAILABLE");
        Ok(())
    }
    pub fn busy(&self) -> bool {
        !self.jobs.is_empty()
    }
    pub fn account(&self, platform: Platform) -> Option<&Account> {
        self.accounts.get(platform)
    }

    fn missing(&self, platform: Platform) -> Vec<&'static str> {
        let config = self.config.platform(platform);
        let mut missing = Vec::new();
        if !platform.oauth() {
            return missing;
        }
        if config.client_id.is_none() {
            missing.push("client_id");
        }
        if platform.client_secret() == "required" && config.client_secret_ref.is_none() {
            missing.push("client_secret");
        }
        missing
    }

    /// Metadata only. Nothing reachable from here is a token, secret or key.
    pub fn status(&self) -> Value {
        let platforms: Vec<Value> = Platform::ALL
            .iter()
            .map(|&platform| {
                let config = self.config.platform(platform);
                let port = config.redirect_port.unwrap_or(store::DEFAULT_REDIRECT_PORT);
                let job = self.jobs.get(&platform).map(|job| {
                    json!({"kind":job.work.name(),"started_at":job.started_at,
                        "phase":if job.pending.is_some() {"awaiting_user"} else {"working"},
                        "cancel_requested":job.cancel.load(Ordering::Relaxed),
                        "authorization":job.pending})
                });
                json!({"platform":platform,"label":platform.label(),"mode":platform.mode(),
                    "official_api":platform.oauth(),"limits":platform.limits(),
                    "register_url":platform.register_url(),
                    "client_id":config.client_id,"client_secret":platform.client_secret(),
                    "client_secret_set":config.client_secret_ref.is_some(),
                    "redirect_uri":match platform {
                        Platform::Kick => Some(kick::redirect_uri(port)),
                        Platform::Youtube => Some("http://127.0.0.1 (puerto libre elegido al conectar)".to_owned()),
                        _ => None,
                    },
                    "missing":self.missing(platform),
                    "test_endpoints":config.endpoints.is_some(),
                    "account":self.accounts.get(platform).map(|account| json!({
                        "account_id":account.account_id,"login":account.login,
                        "display_name":account.display_name,"scopes":account.scopes,
                        "connected_at":account.connected_at,"refreshed_at":account.refreshed_at,
                        "access_expires_at":account.access_expires_at,
                        "needs_reconnect":account.needs_reconnect,
                        "destination_id":account.destination.as_ref().map(|d|&d.id),
                        "key_synced_at":account.destination.as_ref().map(|d|d.synced_at),
                        "broadcast":account.broadcast})),
                    "job":job,"last":self.last.get(&platform)})
            })
            .collect();
        json!({"version":1,"platforms":platforms,"load_error":self.load_error,"now":now_unix(),
            "secrets_exposed":false,"automatic_start":false,"background_network":false})
    }

    pub fn configure(
        &mut self,
        platform: Platform,
        client_id: Option<String>,
    ) -> anyhow::Result<()> {
        self.available()?;
        anyhow::ensure!(platform.oauth(), "PLATFORM_MANUAL_ONLY");
        anyhow::ensure!(!self.jobs.contains_key(&platform), "CONNECTOR_BUSY");
        anyhow::ensure!(self.accounts.get(platform).is_none(), "DISCONNECT_FIRST");
        anyhow::ensure!(
            client_id.as_deref().is_none_or(store::valid_client_id),
            "INVALID_CLIENT_ID"
        );
        let mut candidate = self.config.clone();
        candidate.platforms.entry(platform).or_default().client_id = client_id;
        self.save_config(candidate)
    }
    fn save_config(&mut self, candidate: Config) -> anyhow::Result<()> {
        self.files
            .save_config(&candidate)
            .map_err(|_| anyhow::anyhow!("CONNECTOR_STORE_WRITE_FAILED"))?;
        self.config = candidate;
        Ok(())
    }
    fn save_accounts(&mut self, candidate: Accounts) -> anyhow::Result<()> {
        self.files
            .save_accounts(&candidate)
            .map_err(|_| anyhow::anyhow!("CONNECTOR_STORE_WRITE_FAILED"))?;
        self.accounts = candidate;
        Ok(())
    }
    /// Local UI only: the secret goes straight to the vault. `None` removes it.
    pub fn set_client_secret_local(
        &mut self,
        platform: Platform,
        secret: Option<Secret>,
    ) -> anyhow::Result<()> {
        self.available()?;
        anyhow::ensure!(platform.client_secret() != "none", "PLATFORM_MANUAL_ONLY");
        anyhow::ensure!(!self.jobs.contains_key(&platform), "CONNECTOR_BUSY");
        anyhow::ensure!(self.accounts.get(platform).is_none(), "DISCONNECT_FIRST");
        let binding = store::client_secret_binding(platform);
        let reference = match &secret {
            Some(secret) => {
                anyhow::ensure!(
                    (1..=512).contains(&secret.expose().len())
                        && secret.expose().iter().all(|b| b.is_ascii_graphic()),
                    "INVALID_CLIENT_SECRET"
                );
                Some(self.services.vault.store_token(&binding, secret)?)
            }
            None => None,
        };
        let mut candidate = self.config.clone();
        let old = std::mem::replace(
            &mut candidate
                .platforms
                .entry(platform)
                .or_default()
                .client_secret_ref,
            reference.clone(),
        );
        if let Err(error) = self.save_config(candidate) {
            if let Some(reference) = reference {
                let _ = self.services.vault.delete(&reference, &binding);
            }
            return Err(error);
        }
        if let Some(old) = old {
            let _ = self.services.vault.delete(&old, &binding);
        }
        Ok(())
    }

    pub fn start(&mut self, platform: Platform, work: Work) -> anyhow::Result<()> {
        self.available()?;
        anyhow::ensure!(platform.oauth(), "PLATFORM_MANUAL_ONLY");
        anyhow::ensure!(!self.jobs.contains_key(&platform), "CONNECTOR_BUSY");
        let config = self.config.platform(platform);
        let account = self.accounts.get(platform).cloned();
        match (&work, &account) {
            (Work::Connect, Some(_)) => anyhow::bail!("ACCOUNT_ALREADY_CONNECTED"),
            (Work::Connect, None) => {}
            (_, None) => anyhow::bail!("ACCOUNT_NOT_CONNECTED"),
            _ => {}
        }
        if let Work::Broadcast { title, privacy, .. } = &work {
            anyhow::ensure!(platform == Platform::Youtube, "BROADCAST_NOT_SUPPORTED");
            anyhow::ensure!(
                !title.trim().is_empty()
                    && title == title.trim()
                    && title.chars().count() <= 100
                    && !title
                        .chars()
                        .any(|c| c.is_control() || c == '<' || c == '>'),
                "INVALID_BROADCAST_TITLE"
            );
            anyhow::ensure!(youtube::valid_privacy(privacy), "INVALID_BROADCAST_PRIVACY");
        }
        // The account keeps the Client ID it was authorised with.
        let client_id = match &account {
            Some(account) => account.client_id.clone(),
            None => config
                .client_id
                .clone()
                .ok_or_else(|| anyhow::anyhow!("CLIENT_ID_MISSING"))?,
        };
        if platform.client_secret() == "required" && !matches!(work, Work::Disconnect) {
            anyhow::ensure!(config.client_secret_ref.is_some(), "CLIENT_SECRET_REQUIRED");
        }
        let endpoints = Endpoints::resolve(platform, config.endpoints.as_ref());
        let http: Arc<dyn Http> = Arc::new(NativeHttp {
            allow_loopback_http: endpoints.custom,
        });
        let cancel = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = channel();
        let ctx = Ctx {
            http,
            vault: self.services.vault.clone(),
            cancel: cancel.clone(),
            events: sender,
            min_poll: self.services.min_poll,
            authorization_timeout: self.services.authorization_timeout,
        };
        let secret_ref = config.client_secret_ref.clone();
        let redirect_port = config.redirect_port.unwrap_or(store::DEFAULT_REDIRECT_PORT);
        let thread_work = work.clone();
        std::thread::Builder::new()
            .name(format!("motive-connector-{}", platform.name()))
            .spawn(move || {
                let result = (|| -> anyhow::Result<Outcome> {
                    let client_secret = match &secret_ref {
                        Some(reference) => Some(
                            ctx.vault
                                .load_token(reference, &store::client_secret_binding(platform))?,
                        ),
                        None => None,
                    };
                    let client = Client {
                        client_id,
                        client_secret,
                        redirect_port,
                        endpoints,
                    };
                    run(&ctx, &client, platform, &thread_work, account)
                })();
                // Only the code crosses the thread boundary.
                ctx.emit(Event::Finished(result.map_err(|e| error_code(&e))));
            })
            .map_err(|_| anyhow::anyhow!("CONNECTOR_BUSY"))?;
        self.last.remove(&platform);
        self.jobs.insert(
            platform,
            Job {
                work,
                cancel,
                events: receiver,
                pending: None,
                started_at: now_unix(),
            },
        );
        Ok(())
    }
    pub fn cancel(&mut self, platform: Platform) -> anyhow::Result<()> {
        let job = self
            .jobs
            .get(&platform)
            .ok_or_else(|| anyhow::anyhow!("CONNECTOR_IDLE"))?;
        job.cancel.store(true, Ordering::Relaxed);
        Ok(())
    }
    pub fn cancel_all(&mut self) {
        for job in self.jobs.values() {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Drains worker events. Finished jobs are returned for the owner to apply.
    pub fn poll(&mut self) -> Vec<(Platform, Work, Result<Outcome, String>)> {
        let mut finished = Vec::new();
        for (&platform, job) in &mut self.jobs {
            loop {
                match job.events.try_recv() {
                    Ok(Event::Pending(pending)) => job.pending = Some(pending),
                    Ok(Event::Finished(result)) => {
                        finished.push((platform, job.work.clone(), result));
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        finished.push((
                            platform,
                            job.work.clone(),
                            Err("CONNECTOR_WORKER_LOST".into()),
                        ));
                        break;
                    }
                }
            }
        }
        for (platform, _, _) in &finished {
            self.jobs.remove(platform);
        }
        finished
    }
    /// Applies a finished job to the private stores and records its result.
    /// For a synced destination, `adoption` is the owner's result of saving
    /// the draft in the destination registry (which this module cannot touch).
    pub fn settle(
        &mut self,
        platform: Platform,
        work: &Work,
        result: Result<Outcome, String>,
        adoption: Option<anyhow::Result<()>>,
    ) -> Result<Value, String> {
        let vault = self.services.vault.clone();
        let settled = match result {
            Ok(Outcome::Connected(account)) => {
                let detail = json!({"login":account.login,"display_name":account.display_name});
                let (reference, binding) = (account.token_ref.clone(), account.token_binding());
                self.put_account(account).map(|()| detail).map_err(|error| {
                    // The token item would be unreachable without its record.
                    let _ = vault.delete(&reference, &binding);
                    error_code(&error)
                })
            }
            Ok(Outcome::Refreshed(account)) => {
                let detail = json!({"access_expires_at":account.access_expires_at});
                self.put_account(account)
                    .map(|()| detail)
                    .map_err(|e| error_code(&e))
            }
            Ok(Outcome::Broadcast(account)) => {
                let detail = json!({"broadcast":account.broadcast});
                self.put_account(account)
                    .map(|()| detail)
                    .map_err(|e| error_code(&e))
            }
            Ok(Outcome::Synced {
                account,
                spec,
                replaced,
            }) => {
                let link = account.destination.clone().expect("synced link");
                match adoption.unwrap_or_else(|| Err(anyhow::anyhow!("DESTINATION_UNAVAILABLE"))) {
                    Err(error) => {
                        // No destination references the new key: remove it.
                        let _ = vault.delete(&link.credential_ref, &link.binding);
                        Err(error_code(&error))
                    }
                    Ok(()) => {
                        let saved = self.put_account(account);
                        if saved.is_ok()
                            && let Some(old) = replaced.filter(|old| {
                                old.id == link.id && old.credential_ref != link.credential_ref
                            })
                        {
                            // Superseded by the key just stored for the same destination.
                            let _ = vault.delete(&old.credential_ref, &old.binding);
                        }
                        saved
                            .map(|()| {
                                json!({"destination_id":spec.id,"host":spec.host.as_str(),
                                    "port":spec.port,"application":spec.application.as_str(),
                                    "approval":"draft","selected":false})
                            })
                            .map_err(|e| error_code(&e))
                    }
                }
            }
            Ok(Outcome::Disconnected { revoked }) => self
                .remove_account(platform)
                .map(|()| json!({"revoked_at_platform":revoked,"destination_kept":true}))
                .map_err(|e| error_code(&e)),
            Err(code) => {
                if matches!(code.as_str(), "TOKEN_REVOKED" | "CONNECTOR_SECRET_MISSING")
                    && let Some(mut account) = self.accounts.get(platform).cloned()
                {
                    account.needs_reconnect = true;
                    let _ = self.put_account(account);
                }
                Err(code)
            }
        };
        self.record(platform, work, settled.clone());
        settled
    }
    pub fn record(&mut self, platform: Platform, work: &Work, result: Result<Value, String>) {
        let mut entry = json!({"kind":work.name(),"finished_at":now_unix(),"ok":result.is_ok()});
        match result {
            Ok(detail) => entry["detail"] = detail,
            Err(code) => {
                entry["error"] = json!({"code":code,"message":explain(&code)});
            }
        }
        self.last.insert(platform, entry);
    }
    pub fn put_account(&mut self, account: Account) -> anyhow::Result<()> {
        let mut candidate = self.accounts.clone();
        candidate.put(account);
        self.save_accounts(candidate)
    }
    pub fn remove_account(&mut self, platform: Platform) -> anyhow::Result<()> {
        let mut candidate = self.accounts.clone();
        candidate.remove(platform);
        self.save_accounts(candidate)
    }
}

/// Keeps a known code; anything else (an io or parse error text) is replaced
/// so that no library message can carry request data out of a worker.
fn error_code(error: &anyhow::Error) -> String {
    let text = error.to_string();
    if !text.is_empty()
        && text.len() <= 64
        && text
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
    {
        text
    } else {
        "CONNECTOR_INTERNAL_ERROR".into()
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum ConnectorCommand {
    Connectors,
    ConfigureConnector {
        platform: Platform,
        client_id: Option<String>,
    },
    ConnectAccount {
        platform: Platform,
    },
    CancelConnectorJob {
        platform: Platform,
    },
    RefreshConnector {
        platform: Platform,
    },
    SyncConnectorDestination {
        platform: Platform,
    },
    PrepareConnectorBroadcast {
        platform: Platform,
        title: String,
        privacy: String,
        made_for_kids: bool,
    },
    DisconnectAccount {
        platform: Platform,
    },
}
pub fn is_query(op: &str) -> bool {
    op == "connectors"
}

/// MCP tool descriptors; CLI uses the same operations through `motive ctl`.
pub fn tools() -> Vec<Value> {
    let tool = crate::control::tool;
    let platform = json!({"platform":{"enum":["twitch","youtube","kick","tiktok"]}});
    vec![
        tool(
            "connectors",
            "Estado de los conectores de plataforma: aplicación configurada, cuenta conectada, operación en curso y límites oficiales. Nunca devuelve tokens, secretos ni claves de emisión.",
            json!({}),
            &[],
            true,
        ),
        tool(
            "configure_connector",
            "Guarda o borra (null) el Client ID público de la aplicación que el propietario registró en la plataforma. No acepta secretos ni direcciones de servidor.",
            json!({"platform":platform["platform"],"client_id":{"type":["string","null"],"maxLength":256}}),
            &["platform", "client_id"],
            false,
        ),
        tool(
            "connect_account",
            "Inicia la autorización OAuth oficial. El propietario la completa en su navegador con el código o la dirección que muestra `connectors`; Motive guarda el permiso solo en el llavero.",
            platform.clone(),
            &["platform"],
            false,
        ),
        tool(
            "cancel_connector_job",
            "Pide cancelar la operación en curso de una plataforma.",
            platform.clone(),
            &["platform"],
            false,
        ),
        tool(
            "refresh_connector",
            "Renueva ahora el permiso de la cuenta conectada.",
            platform.clone(),
            &["platform"],
            false,
        ),
        tool(
            "sync_connector_destination",
            "Obtiene la ingesta RTMPS y la clave por la API oficial, guarda la clave en el llavero y crea o actualiza un destino en borrador. No lo aprueba, no lo selecciona y no inicia ninguna emisión.",
            platform.clone(),
            &["platform"],
            false,
        ),
        tool(
            "prepare_connector_broadcast",
            "Solo YouTube: crea una emisión con inicio y fin automáticos y la vincula al flujo de Motive. No transmite nada.",
            json!({"platform":platform["platform"],"title":{"type":"string","minLength":1,"maxLength":100},"privacy":{"enum":["private","unlisted","public"]},"made_for_kids":{"type":"boolean"}}),
            &["platform", "title", "privacy", "made_for_kids"],
            false,
        ),
        tool(
            "disconnect_account",
            "Revoca el permiso en la plataforma si responde y borra los tokens del llavero. El destino creado se conserva hasta que el propietario lo elimine.",
            platform,
            &["platform"],
            false,
        ),
    ]
}
