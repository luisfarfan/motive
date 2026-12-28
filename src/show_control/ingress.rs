//! Admission of events that do not come from the deck. The rules, budgets,
//! ledger and journal are the same; only the door is different.
use super::*;

#[derive(Clone, Debug)]
pub(in crate::core) struct ConfigurationParts {
    pub config: Config,
    pub deck: Deck,
}
/// How the jobs of one submitted event ended.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::core) enum Ended {
    Completed,
    /// Refused before touching the production; the code says why.
    Refused(String),
    Failed(String),
}
// Leaves room for what is already queued before the hard limits of 512/4096.
const OPERATIONS: usize = 480;
const RECORDS: usize = 3900;

fn problem(code: &str, message: &str) -> Error {
    Error::new(code, message)
}
impl Production {
    pub(in crate::core) fn show_control_parts(&self) -> Option<ConfigurationParts> {
        self.show_control.as_ref().map(|state| ConfigurationParts {
            config: state.original_config.clone(),
            deck: state.deck.deck().clone(),
        })
    }
    /// Replaces the configuration without a new session when one exists: its
    /// journal, counters, cooldowns and unrelated rules stay. It never arms a
    /// restored configuration on behalf of the person.
    pub(in crate::core) fn replace_show_control_rules(
        &mut self,
        parts: ConfigurationParts,
        rebind: bool,
    ) -> Result<(), Error> {
        let fingerprint = self.show_control_binding_fingerprint();
        let Some(state) = &self.show_control else {
            return self.configure_show_control(parts.config, parts.deck);
        };
        if !state.armed {
            return Err(problem(
                "SHOW_CONTROL_DISARMED",
                "Review and arm the restored configuration first",
            ));
        }
        if state.project_fingerprint != fingerprint && !rebind {
            return Err(problem(
                "SHOW_CONTROL_BINDINGS_CHANGED",
                "Review the deck after production identities or resource bindings change",
            ));
        }
        if state.blocks_reconfiguration() {
            return Err(problem(
                "SHOW_CONTROL_BUSY",
                "Complete or reconcile the current session before reconfiguration",
            ));
        }
        validate_configuration_bindings(&parts.config, &parts.deck, self.graph())?;
        let compiled = bind_deck(parts.config.clone(), &parts.deck)?;
        let state = self.show_control.as_mut().expect("checked above");
        if *state.deck.deck() != parts.deck {
            state.deck = DeckRuntime::new(parts.deck)?;
        }
        state.runtime.as_mut().expect("idle runtime").config = compiled;
        state.original_config = parts.config;
        state.project_fingerprint = fingerprint;
        self.bump_external_revision();
        Ok(())
    }
    /// Drops a session that holds nothing of the person's own.
    pub(in crate::core) fn close_show_control(&mut self) -> Result<(), Error> {
        if self
            .show_control
            .as_ref()
            .is_some_and(State::blocks_reconfiguration)
        {
            return Err(problem(
                "SHOW_CONTROL_BUSY",
                "Complete or reconcile the current session first",
            ));
        }
        self.show_control = None;
        self.bump_external_revision();
        Ok(())
    }
    /// Why an event cannot be admitted now, before looking at any rule.
    pub(in crate::core) fn show_control_gate(&self) -> Result<(), Error> {
        let state = self
            .show_control
            .as_ref()
            .ok_or_else(|| problem("SHOW_CONTROL_UNCONFIGURED", "No Show Control configuration"))?;
        if state.failure.is_some() {
            return Err(problem(
                "SHOW_CONTROL_RECOVERY_REQUIRED",
                "Durability failure requires reconciliation",
            ));
        }
        if !state.armed {
            return Err(problem(
                "SHOW_CONTROL_DISARMED",
                "Explicitly arm the restored configuration first",
            ));
        }
        if state.project_fingerprint != self.show_control_binding_fingerprint() {
            return Err(problem(
                "SHOW_CONTROL_BINDINGS_CHANGED",
                "Review the deck after production identities or resource bindings change",
            ));
        }
        Ok(())
    }
    pub(in crate::core) fn show_control_clock(&self) -> u64 {
        self.show_control.as_ref().map_or(0, State::now)
    }
    pub(in crate::core) fn show_control_wants(&self, event: &Event, trust: &Trust) -> bool {
        let snapshot = self.show_control_production_snapshot();
        self.show_control
            .as_ref()
            .and_then(|state| state.runtime.as_ref())
            .is_some_and(|runtime| runtime.wants(event, trust, &snapshot))
    }
    pub(in crate::core) fn submit_show_control_event(
        &mut self,
        event: Event,
        trust: &Trust,
    ) -> Result<Vec<u64>, Error> {
        self.show_control_gate()?;
        let snapshot = self.show_control_production_snapshot();
        let state = self.show_control.as_mut().expect("checked by the gate");
        let runtime = state.runtime.as_mut().expect("idle runtime");
        runtime.submit(event, trust, &snapshot)
    }
    /// `None` while any of these jobs is still going.
    pub(in crate::core) fn show_control_ended(&self, ids: &[u64]) -> Option<Ended> {
        let Some(runtime) = self.show_control.as_ref().and_then(|s| s.runtime.as_ref()) else {
            return Some(Ended::Failed("CORE_SESSION_CHANGED".into()));
        };
        let mut ended = Ended::Completed;
        for id in ids {
            let Some(job) = runtime.jobs.iter().find(|job| job.id == *id) else {
                return Some(Ended::Failed("CORE_SESSION_CHANGED".into()));
            };
            if !job.state.terminal() {
                return None;
            }
            let code = || {
                job.records
                    .last()
                    .and_then(|record| record.code.clone())
                    .unwrap_or_else(|| format!("{:?}", job.state).to_uppercase())
            };
            match job.state {
                JobState::Completed => {}
                JobState::Rejected => ended = Ended::Refused(code()),
                _ => ended = Ended::Failed(code()),
            }
        }
        Some(ended)
    }
    pub(in crate::core) fn show_control_nearly_full(&self) -> bool {
        self.show_control.as_ref().is_some_and(|state| {
            state.operations.len() >= OPERATIONS || state.journal.records() >= RECORDS
        })
    }
    /// Continues in a new session file with the same rules, deck and counters.
    /// The full journal stays on disk; nothing is evicted from it.
    pub(in crate::core) fn rotate_show_control(&mut self) -> Result<(), Error> {
        let Some(state) = &self.show_control else {
            return Ok(());
        };
        if state.blocks_reconfiguration() {
            return Err(problem("SHOW_CONTROL_BUSY", "A job is still running"));
        }
        let mut config = state.original_config.clone();
        config.variables = state
            .runtime
            .as_ref()
            .expect("idle runtime")
            .variables
            .clone();
        let next = State::new(
            config,
            state.deck.deck().clone(),
            state.project_fingerprint.clone(),
            state.armed,
        )?;
        self.show_control = Some(next);
        self.bump_external_revision();
        Ok(())
    }
}
