//! Private connector files: `connectors/config.json` (Client IDs the owner
//! registered) and `connectors/accounts.json` (connected-account metadata and
//! opaque vault references). Neither file ever holds a token, key or secret.
use super::{Platform, http::loopback_base, vault::valid_token_ref};
use crate::core::output::valid_credential_ref;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const MAX_BYTES: usize = 64 * 1024;
pub const DEFAULT_REDIRECT_PORT: u16 = 47_821;
static NEXT_TEMP: AtomicU64 = AtomicU64::new(1);

/// Stand-in servers for local verification. Every base must be
/// `http://127.0.0.1:PORT`; a real platform is always reached at its built-in
/// https address, which this file cannot change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EndpointOverride {
    pub auth: String,
    pub token: String,
    pub api: String,
    pub ingest: String,
}
impl EndpointOverride {
    fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            [&self.auth, &self.token, &self.api, &self.ingest]
                .iter()
                .all(|base| loopback_base(base)),
            "INVALID_CONNECTOR_ENDPOINT"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlatformConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    /// Opaque vault reference; the secret itself is only in the Keychain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_secret_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redirect_port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoints: Option<EndpointOverride>,
}
pub fn valid_client_id(value: &str) -> bool {
    (1..=256).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub version: u8,
    #[serde(default)]
    pub platforms: BTreeMap<Platform, PlatformConfig>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            version: 1,
            platforms: BTreeMap::new(),
        }
    }
}
impl Config {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(self.version == 1, "INVALID_CONNECTOR_CONFIG");
        for (platform, config) in &self.platforms {
            anyhow::ensure!(platform.oauth(), "INVALID_CONNECTOR_CONFIG");
            anyhow::ensure!(
                config.client_id.as_deref().is_none_or(valid_client_id),
                "INVALID_CLIENT_ID"
            );
            anyhow::ensure!(
                config
                    .client_secret_ref
                    .as_deref()
                    .is_none_or(valid_token_ref),
                "INVALID_CONNECTOR_CONFIG"
            );
            anyhow::ensure!(
                config.redirect_port.is_none_or(|port| port >= 1024),
                "INVALID_REDIRECT_PORT"
            );
            if let Some(endpoints) = &config.endpoints {
                endpoints.validate()?;
            }
        }
        Ok(())
    }
    pub fn platform(&self, platform: Platform) -> PlatformConfig {
        self.platforms.get(&platform).cloned().unwrap_or_default()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkedDestination {
    pub id: String,
    pub credential_ref: String,
    /// Canonical v2 destination binding the key was stored under.
    pub binding: String,
    pub synced_at: u64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Broadcast {
    pub id: String,
    pub title: String,
    pub privacy: String,
    pub made_for_kids: bool,
    pub created_at: u64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    pub platform: Platform,
    pub account_id: String,
    pub login: String,
    pub display_name: String,
    pub client_id: String,
    pub scopes: Vec<String>,
    pub connected_at: u64,
    pub access_expires_at: u64,
    pub refreshed_at: u64,
    pub token_ref: String,
    pub needs_reconnect: bool,
    pub destination: Option<LinkedDestination>,
    pub stream_id: Option<String>,
    pub broadcast: Option<Broadcast>,
}
fn printable(value: &str, max: usize) -> bool {
    !value.is_empty() && value.chars().count() <= max && !value.chars().any(char::is_control)
}
impl Account {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.platform.oauth()
                && printable(&self.account_id, 128)
                && printable(&self.login, 128)
                && printable(&self.display_name, 128)
                && valid_client_id(&self.client_id)
                && self.scopes.len() <= 32
                && self.scopes.iter().all(|s| printable(s, 128))
                && valid_token_ref(&self.token_ref)
                && self.stream_id.as_deref().is_none_or(|s| printable(s, 128))
                && self.destination.as_ref().is_none_or(|d| {
                    valid_credential_ref(&d.credential_ref)
                        && printable(&d.id, 48)
                        && printable(&d.binding, 1024)
                })
                && self.broadcast.as_ref().is_none_or(|b| {
                    printable(&b.id, 128)
                        && printable(&b.title, 100)
                        && ["private", "unlisted", "public"].contains(&b.privacy.as_str())
                }),
            "INVALID_CONNECTOR_ACCOUNT"
        );
        Ok(())
    }
    /// Keychain binding of this account's token item. Metadata, not a secret.
    pub fn token_binding(&self) -> String {
        token_binding(self.platform, &self.account_id, &self.client_id)
    }
}
pub fn token_binding(platform: Platform, account_id: &str, client_id: &str) -> String {
    serde_json::json!({"version":1,"kind":"account","platform":platform,
        "account_id":account_id,"client_id":client_id})
    .to_string()
}
pub fn client_secret_binding(platform: Platform) -> String {
    serde_json::json!({"version":1,"kind":"client_secret","platform":platform}).to_string()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Accounts {
    pub version: u8,
    pub accounts: Vec<Account>,
}
impl Default for Accounts {
    fn default() -> Self {
        Self {
            version: 1,
            accounts: Vec::new(),
        }
    }
}
impl Accounts {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(self.version == 1, "INVALID_CONNECTOR_ACCOUNTS");
        let mut seen = std::collections::BTreeSet::new();
        for account in &self.accounts {
            account.validate()?;
            // One account per platform in this version.
            anyhow::ensure!(seen.insert(account.platform), "INVALID_CONNECTOR_ACCOUNTS");
        }
        Ok(())
    }
    pub fn get(&self, platform: Platform) -> Option<&Account> {
        self.accounts.iter().find(|a| a.platform == platform)
    }
    pub fn put(&mut self, account: Account) {
        self.accounts.retain(|a| a.platform != account.platform);
        self.accounts.push(account);
        self.accounts.sort_by_key(|a| a.platform);
    }
    pub fn remove(&mut self, platform: Platform) {
        self.accounts.retain(|a| a.platform != platform);
    }
}

/// `<data>/connectors`, created 0700 and refused if anything else is there.
pub fn private_directory(directory: &Path) -> anyhow::Result<()> {
    if !directory.exists() {
        fs::DirBuilder::new().mode(0o700).create(directory)?;
    }
    let metadata = directory.symlink_metadata()?;
    anyhow::ensure!(
        metadata.is_dir()
            && metadata.uid() == unsafe { libc::geteuid() }
            && metadata.permissions().mode() & 0o777 == 0o700,
        "INVALID_CONNECTOR_DIRECTORY"
    );
    Ok(())
}
fn private_file(metadata: &fs::Metadata) -> bool {
    metadata.is_file()
        && metadata.uid() == unsafe { libc::geteuid() }
        && metadata.permissions().mode() & 0o777 == 0o600
}
/// None when the file does not exist yet.
pub fn read_private(path: &Path) -> anyhow::Result<Option<Vec<u8>>> {
    match path.symlink_metadata() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
        Ok(_) => {}
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    let metadata = file.metadata()?;
    anyhow::ensure!(
        private_file(&metadata) && metadata.len() <= MAX_BYTES as u64,
        "INVALID_CONNECTOR_FILE"
    );
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    anyhow::ensure!(bytes.len() <= MAX_BYTES, "INVALID_CONNECTOR_FILE");
    Ok(Some(bytes))
}
/// Exclusive 0600 temporary file, fsync, atomic rename, directory fsync.
pub fn write_private(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let directory = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("INVALID_CONNECTOR_FILE"))?;
    private_directory(directory)?;
    if let Ok(metadata) = path.symlink_metadata() {
        anyhow::ensure!(private_file(&metadata), "INVALID_CONNECTOR_FILE");
    }
    anyhow::ensure!(bytes.len() <= MAX_BYTES, "INVALID_CONNECTOR_FILE");
    let temporary = path.with_file_name(format!(
        ".connectors-{}-{}.tmp",
        std::process::id(),
        NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&temporary)?;
    let result = (|| -> anyhow::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&temporary, path)?;
        fs::File::open(directory)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

pub struct Files {
    pub config: PathBuf,
    pub accounts: PathBuf,
}
impl Files {
    pub fn new(directory: &Path) -> Self {
        Self {
            config: directory.join("config.json"),
            accounts: directory.join("accounts.json"),
        }
    }
    pub fn load_config(&self) -> anyhow::Result<Config> {
        let Some(bytes) = read_private(&self.config)? else {
            return Ok(Config::default());
        };
        let config: Config = serde_json::from_slice(&bytes)
            .map_err(|_| anyhow::anyhow!("INVALID_CONNECTOR_CONFIG"))?;
        config.validate()?;
        Ok(config)
    }
    pub fn save_config(&self, config: &Config) -> anyhow::Result<()> {
        config.validate()?;
        write_private(&self.config, &serde_json::to_vec_pretty(config)?)
    }
    pub fn load_accounts(&self) -> anyhow::Result<Accounts> {
        let Some(bytes) = read_private(&self.accounts)? else {
            return Ok(Accounts::default());
        };
        let accounts: Accounts = serde_json::from_slice(&bytes)
            .map_err(|_| anyhow::anyhow!("INVALID_CONNECTOR_ACCOUNTS"))?;
        accounts.validate()?;
        Ok(accounts)
    }
    pub fn save_accounts(&self, accounts: &Accounts) -> anyhow::Result<()> {
        accounts.validate()?;
        write_private(&self.accounts, &serde_json::to_vec_pretty(accounts)?)
    }
}
