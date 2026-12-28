//! H23 connectors on the one Production owner. Workers do the network and
//! Keychain work; this file only starts them, applies their results on the
//! owner thread and turns a synced ingest into a draft destination.
use super::{
    Production, command_error,
    connectors::{ConnectorCommand, Outcome, Platform, Services, State, Work, vault::Secret},
};
use serde_json::{Value, json};

pub(super) fn new_state() -> State {
    State::new(
        &super::data_dir().join("connectors"),
        Services::production(),
    )
}

impl Production {
    /// Metadata only: no token, client secret or stream key is reachable here.
    pub fn connectors_status(&self) -> Value {
        self.connectors.status()
    }
    fn connector_admit(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.shutdown_pending && !self.shutdown_requested,
            "SHUTDOWN_PENDING"
        );
        Ok(())
    }
    /// A destination with this ID that the connected account did not create.
    fn connector_destination_conflict(&self, platform: Platform, id: &str) -> bool {
        let exists = self.destinations_status()["destinations"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|row| row["destination"]["id"] == id);
        let linked = self
            .connectors
            .account(platform)
            .and_then(|account| account.destination.as_ref())
            .is_some_and(|link| link.id == id);
        exists && !linked
    }
    pub fn start_connector(&mut self, platform: Platform, work: Work) -> anyhow::Result<()> {
        self.connector_admit()?;
        if matches!(work, Work::Sync) {
            // Fail before any network call if the draft could not be saved now.
            self.connector_destination_admitted()?;
            if let Some(account) = self.connectors.account(platform) {
                let id = super::connectors::destination_id(platform, &account.login);
                anyhow::ensure!(
                    !self.connector_destination_conflict(platform, &id),
                    "DESTINATION_ID_CONFLICT"
                );
            }
        }
        self.connectors.start(platform, work)?;
        self.bump_external_revision();
        Ok(())
    }
    pub fn cancel_connector(&mut self, platform: Platform) -> anyhow::Result<()> {
        self.connectors.cancel(platform)
    }
    pub fn configure_connector(
        &mut self,
        platform: Platform,
        client_id: Option<String>,
    ) -> anyhow::Result<()> {
        self.connector_admit()?;
        self.connectors.configure(platform, client_id)?;
        self.bump_external_revision();
        Ok(())
    }
    /// Local UI only; deliberately not a Command. The text goes to the
    /// Keychain and is not kept, echoed or logged.
    pub fn set_connector_client_secret_local(
        &mut self,
        platform: Platform,
        secret: Option<String>,
    ) -> anyhow::Result<()> {
        self.connector_admit()?;
        self.connectors
            .set_client_secret_local(platform, secret.map(Secret::from_string))?;
        self.bump_external_revision();
        Ok(())
    }
    pub(super) fn poll_connectors(&mut self) {
        if self.shutdown_pending {
            // Closing waits for workers so that no stored token loses its record.
            self.connectors.cancel_all();
        }
        for (platform, work, result) in self.connectors.poll() {
            let adoption = match &result {
                Ok(Outcome::Synced { spec, .. }) => {
                    Some(if self.connector_destination_conflict(platform, &spec.id) {
                        Err(anyhow::anyhow!("DESTINATION_ID_CONFLICT"))
                    } else {
                        self.adopt_connector_destination(spec.clone())
                    })
                }
                _ => None,
            };
            let settled = self.connectors.settle(platform, &work, result, adoption);
            self.last_action = match (&work, &settled) {
                (Work::Connect, Ok(_)) => format!("Cuenta de {} conectada", platform.label()),
                (Work::Refresh, Ok(_)) => format!("Permiso de {} renovado", platform.label()),
                (Work::Sync, Ok(_)) => format!(
                    "Destino de {} creado en borrador; requiere revisión local",
                    platform.label()
                ),
                (Work::Broadcast { .. }, Ok(_)) => {
                    format!(
                        "Emisión de {} preparada; no se transmite nada",
                        platform.label()
                    )
                }
                (Work::Disconnect, Ok(_)) => format!("Cuenta de {} desconectada", platform.label()),
                (_, Err(code)) => format!("{} · {code}", platform.label()),
            };
            self.bump_external_revision();
        }
    }
    pub(super) fn apply_connector(&mut self, command: ConnectorCommand) -> Value {
        let result = match command {
            ConnectorCommand::Connectors => Ok(()),
            ConnectorCommand::ConfigureConnector {
                platform,
                client_id,
            } => self.configure_connector(platform, client_id),
            ConnectorCommand::ConnectAccount { platform } => {
                self.start_connector(platform, Work::Connect)
            }
            ConnectorCommand::CancelConnectorJob { platform } => self.cancel_connector(platform),
            ConnectorCommand::RefreshConnector { platform } => {
                self.start_connector(platform, Work::Refresh)
            }
            ConnectorCommand::SyncConnectorDestination { platform } => {
                self.start_connector(platform, Work::Sync)
            }
            ConnectorCommand::PrepareConnectorBroadcast {
                platform,
                title,
                privacy,
                made_for_kids,
            } => self.start_connector(
                platform,
                Work::Broadcast {
                    title,
                    privacy,
                    made_for_kids,
                },
            ),
            ConnectorCommand::DisconnectAccount { platform } => {
                self.start_connector(platform, Work::Disconnect)
            }
        };
        match result {
            Ok(()) => {
                json!({"ok":true,"pid":std::process::id(),"revision":self.revision,
                    "connectors":self.connectors_status()})
            }
            Err(error) => {
                let mut reply = command_error(error);
                if let Some(code) = reply["error"]["code"].as_str().map(str::to_owned) {
                    reply["error"]["message"] = json!(super::connectors::explain(&code));
                }
                reply
            }
        }
    }
}
