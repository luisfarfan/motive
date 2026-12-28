//! Chat and alerts on the one Production owner, once per UI heartbeat.
//! Nothing here blocks: the worker owns the socket, libobs owns the picture.
use super::{
    Command, Production, admit_shutdown_mutation, command_error,
    overlays::{Definition, OverlayCommand, Widget, WidgetKind, chat},
    show_control::Ended,
    social::{
        SocialCommand, State, TestEvent, alerts,
        event::{Body, SocialEvent, provider_name},
        explain,
    },
};
use crate::scene::Layouts;
use motive_show_control::runtime::Trust;
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::PathBuf};

/// Older events are confirmed to Connect but not shown: a reconnection must
/// not replay an hour of chat over the picture.
const FRESH_MS: u64 = 60_000;
const PER_HEARTBEAT: usize = 256;
const MOMENTARY: [&str; 6] = [
    "STALE_REVISION",
    "PRODUCTION_BUSY",
    "ANIMATION_BUSY",
    "TRANSITION_BUSY",
    "SOURCE_NOT_READY",
    "CONCURRENT_MUTATION",
];

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}
pub(super) fn new_state() -> State {
    // Set by whoever launches the process (tests, an unusual data folder).
    let socket = std::env::var_os("MOTIVE_CONNECT_SOCKET").map_or_else(
        || {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                .join("Library/Application Support/local.motive.connect/run/connect.sock")
        },
        PathBuf::from,
    );
    State::load(&super::data_dir(), socket)
}
fn trust(simulated: bool) -> Trust {
    let origin = BTreeSet::from([alerts::ORIGIN.to_owned()]);
    Trust {
        authorized_origins: origin.clone(),
        live_simulation_origins: if simulated { origin } else { BTreeSet::new() },
        ..Trust::default()
    }
}

impl Production {
    /// The alert source our rules write to; `None` when they are not installed.
    fn social_alert_source(&self) -> Option<String> {
        use motive_show_control::actions::Action;
        let parts = self.show_control_parts()?;
        let rule = parts
            .config
            .rules
            .iter()
            .find(|r| alerts::is_social_rule(r))?;
        rule.actions.iter().find_map(|action| match action {
            Action::PresentAlert { source_id, .. } => Some(source_id.clone()),
            _ => None,
        })
    }
    pub fn social_alert_preference(&self, kind: alerts::Kind) -> &alerts::Preference {
        &self.social.settings.alerts[&kind]
    }
    fn is_alert_source(&self, id: &str) -> bool {
        self.graph().sources.iter().any(|source| {
            source.id == id
                && matches!(&source.overlay, Some(Definition::Widget { widget }) if widget.kind == WidgetKind::Alert)
        })
    }
    pub fn social_status(&self) -> Value {
        let social = &self.social;
        let source = self.social_alert_source();
        let now = now_ms();
        // A restored Live Deck may hold our rules without being armed yet.
        let blocked = social.blocked.clone().or_else(|| {
            let error = self.show_control_gate().err()?;
            let ours = source.is_some() || social.resume.is_some();
            (ours && error.code == "SHOW_CONTROL_DISARMED").then_some(error.code)
        });
        let chats: Vec<_> = self
            .graph()
            .sources
            .iter()
            .filter_map(|s| match &s.overlay {
                Some(Definition::Chat { chat }) => {
                    Some(json!({"source_id":s.id,"name":s.name,"style":chat.style,"pending_style":social.styles.get(&s.id),
                    "available":social.visible(chat.max_messages, chat.lifetime_seconds, now).len(),
                    "on_screen":self.engine.chat_shown(&s.id)}))
                }
                _ => None,
            })
            .collect();
        let alert_sources: Vec<_> = self
            .graph()
            .sources
            .iter()
            .filter(|s| self.is_alert_source(&s.id))
            .map(|s| json!({"source_id":s.id,"name":s.name}))
            .collect();
        let kinds: Vec<_> = social
            .settings
            .alerts
            .iter()
            .map(|(kind, preference)| {
                let mut value = json!(preference);
                value["kind"] = json!(kind);
                value["quantity"] = json!(kind.quantity());
                value
            })
            .collect();
        json!({"connection":social.connection_status(),
            "show_simulated":social.settings.show_simulated,"hide_commands":social.settings.hide_commands,
            "events":{"chat":social.counters.chat,"hidden_commands":social.counters.commands,
                "too_old":social.counters.stale,"simulated_ignored":social.counters.simulated,
                "alerts_inactive":social.counters.inactive},
            "chat":{"sources":chats},
            "alerts":{"active":source.is_some(),"source_id":source,"sources":alert_sources,"kinds":kinds,
                "changes_pending":social.rules_pending,"resume_source_id":social.resume,
                "queued":social.queue.len(),"on_screen":social.queue.running.is_some(),
                "waiting_for":blocked,"waiting_message":blocked.as_deref().map(explain),
                "raised":social.queue.raised,"filtered":social.queue.filtered,
                "dropped":{"queue_full":social.queue.overflowed,"too_late":social.queue.expired,"failed":social.queue.failed},
                "last_failure":social.last_failure}})
    }
    /// Called at the start of every heartbeat, outside command application.
    pub(super) fn poll_social(&mut self) {
        if self.shutdown_pending || self.shutdown_requested {
            self.social.client = None;
            return;
        }
        let now = now_ms();
        let events = self
            .social
            .client
            .as_ref()
            .map(|client| client.take(PER_HEARTBEAT))
            .unwrap_or_default();
        for event in events {
            if event.simulated && !self.social.settings.show_simulated {
                self.social.counters.simulated += 1;
            } else if now.saturating_sub(event.received_at_ms) > FRESH_MS {
                self.social.counters.stale += 1;
            } else {
                // Counted inside; only a test needs the answer.
                let _ = self.receive_social(event, false, now);
            }
        }
        self.apply_waiting_styles();
        self.resume_alerts();
        self.push_chat(now);
        self.pump_alerts();
    }
    /// An animation or a running alert job would refuse or be disturbed.
    fn style_must_wait(&self) -> bool {
        self.scene_quiescent().is_err() || self.social.queue.running.is_some()
    }
    fn set_chat_style(&mut self, source_id: String, style: chat::ChatStyle) -> anyhow::Result<()> {
        let chat = self
            .graph()
            .sources
            .iter()
            .find(|s| s.id == source_id)
            .and_then(|s| match &s.overlay {
                Some(Definition::Chat { chat }) => Some(chat.restyled(style)),
                _ => None,
            })
            .ok_or_else(|| anyhow::anyhow!("CHAT_SOURCE_INVALID"))?;
        self.update_overlay_definition(source_id, Definition::Chat { chat })
    }
    fn apply_waiting_styles(&mut self) {
        if self.social.styles.is_empty() || self.style_must_wait() {
            return;
        }
        for (source_id, style) in std::mem::take(&mut self.social.styles) {
            // Its box was already valid: this fails only if the source is gone.
            let _ = self.set_chat_style(source_id, style);
        }
    }
    pub(super) fn social_resume_alerts(&mut self) {
        self.social.resume = self.social.settings.alerts_source.clone();
    }
    /// Restores the person's activation once its source exists. It never arms
    /// a Live Deck configuration for them: that waits until they do.
    fn resume_alerts(&mut self) {
        let Some(source_id) = self.social.resume.clone() else {
            return;
        };
        if self.social_alert_source().is_some() {
            self.social.resume = None;
            return;
        }
        let waits = self.show_control_parts().is_some() && self.show_control_gate().is_err();
        if waits || !self.is_alert_source(&source_id) || self.scene_quiescent().is_err() {
            return;
        }
        match self.install_social_rules(&source_id) {
            Err(error) if error.to_string().starts_with("SHOW_CONTROL_BUSY") => {}
            result => {
                self.social.resume = None;
                self.social.last_failure = result
                    .err()
                    .map(|e| e.to_string().split(':').next().unwrap_or("").into());
            }
        }
    }
    fn remember_alerts(&mut self, source_id: Option<String>) -> anyhow::Result<()> {
        self.social.resume = None;
        if self.social.settings.alerts_source != source_id {
            let mut settings = self.social.settings.clone();
            settings.alerts_source = source_id;
            self.social.update(settings)?;
        }
        Ok(())
    }
    /// Whether the event was kept, for the reply to a test.
    fn receive_social(
        &mut self,
        event: SocialEvent,
        test: bool,
        now: u64,
    ) -> Result<(), &'static str> {
        match &event.body {
            Body::Ignored => Ok(()),
            Body::Chat { text } => {
                if self.social.settings.hide_commands && text.starts_with('!') {
                    self.social.counters.commands += 1;
                } else {
                    let text = text.clone();
                    self.social.add_message(&event, text, now);
                }
                Ok(())
            }
            Body::Alert { .. } => {
                if self.social_alert_source().is_none() {
                    self.social.counters.inactive += 1;
                    return Err("ALERTS_INACTIVE");
                }
                if !self.social.queue.push(event, test) {
                    return Err("ALERT_QUEUE_FULL");
                }
                // Ask the rules now, so an event nobody wants does not wait.
                let waiting = self.social.queue.back().expect("just queued");
                let candidate = waiting.show_event(0);
                if !self.show_control_wants(&candidate, &trust(candidate.simulated)) {
                    self.social.queue.drop_back();
                    self.social.queue.filtered += 1;
                    return Err("ALERT_KIND_DISABLED");
                }
                Ok(())
            }
        }
    }
    /// Sends each chat source its current list when it differs from the one it
    /// last accepted, which also covers recreated and restyled sources.
    fn push_chat(&mut self, now: u64) {
        for source in &self
            .project
            .graph
            .as_ref()
            .expect("validated graph")
            .sources
        {
            let Some(Definition::Chat { chat }) = &source.overlay else {
                continue;
            };
            let shown = self
                .social
                .visible(chat.max_messages, chat.lifetime_seconds, now);
            let stamp = self.social.version * 64 + shown.len() as u64;
            if self.engine.chat_stamp(&source.id) == Some(stamp) {
                continue;
            }
            let messages: Vec<_> = shown
                .iter()
                .map(|m| {
                    json!({"id":m.id,"provider":m.provider,"platform":provider_name(&m.provider),
                    "author":m.author,"text":m.text})
                })
                .collect();
            // A failure keeps the old stamp, so the next heartbeat tries again.
            self.engine
                .update_chat(&source.id, &json!({"stamp":stamp,"messages":messages}));
        }
    }
    fn install_social_rules(&mut self, source_id: &str) -> anyhow::Result<()> {
        let current = self.show_control_parts();
        // With nothing of the person's own, a changed graph needs no review.
        let own = current.as_ref().is_none_or(|parts| {
            alerts::owns_deck(&parts.deck) && parts.config.rules.iter().all(alerts::is_social_rule)
        });
        let rules = alerts::rules(&self.social.settings.alerts, source_id);
        let parts = alerts::merge(current, rules, source_id);
        self.replace_show_control_rules(parts, own)
            .map_err(|e| anyhow::anyhow!("{}: {}", e.code, e.message))
    }
    /// Whether the next alert may start. `Err(None)` is an ordinary short wait.
    fn alert_ready(&mut self, source_id: &str) -> Result<(), Option<String>> {
        if let Err(error) = self.show_control_gate() {
            if error.code != "SHOW_CONTROL_BINDINGS_CHANGED"
                || self.install_social_rules(source_id).is_err()
            {
                return Err(Some(error.code));
            }
        }
        if self.scene_quiescent().is_err() {
            return Err(None);
        }
        let graph = self.graph();
        let on_scene = graph.scene(&graph.active_scene).is_ok_and(|scene| {
            scene.layers.iter().any(|layer| {
                layer.source_id == source_id && layer.layouts.get(self.project.variant).visible
            })
        });
        if !on_scene {
            return Err(Some("ALERT_NOT_ON_SCENE".into()));
        }
        let hidden = self.engine.overlay_state()["sources"]
            .as_array()
            .is_some_and(|sources| {
                sources
                    .iter()
                    .any(|s| s["id"] == source_id && s["phase"] == "hidden")
            });
        if hidden { Ok(()) } else { Err(None) }
    }
    /// One alert at a time: the next is submitted only when the previous job
    /// ended and its widget left the screen.
    fn pump_alerts(&mut self) {
        if let Some((ids, _)) = &self.social.queue.running {
            let Some(ended) = self.show_control_ended(ids) else {
                return;
            };
            let (_, waiting) = self.social.queue.running.take().expect("checked above");
            match ended {
                Ended::Completed => self.social.queue.raised += 1,
                Ended::Refused(code) if MOMENTARY.contains(&code.as_str()) => {
                    self.social.last_failure = Some(code);
                    self.social.queue.again(waiting);
                }
                Ended::Refused(code) | Ended::Failed(code) => {
                    self.social.last_failure = Some(code);
                    self.social.queue.failed += 1;
                }
            }
        }
        let Some(source_id) = self.social_alert_source() else {
            self.social.rules_pending = false;
            self.social.blocked = None;
            self.social.queue.clear();
            return;
        };
        if self.social.rules_pending {
            match self.install_social_rules(&source_id) {
                Ok(()) => self.social.rules_pending = false,
                Err(error) if error.to_string().starts_with("SHOW_CONTROL_BUSY") => {}
                Err(error) => {
                    self.social.rules_pending = false;
                    self.social.last_failure =
                        Some(error.to_string().split(':').next().unwrap_or("").into());
                }
            }
        }
        if self.social.queue.front().is_none() {
            self.social.blocked = None;
            return;
        }
        match self.alert_ready(&source_id) {
            Ok(()) => self.social.blocked = None,
            Err(reason) => {
                self.social.blocked = reason;
                return;
            }
        }
        if self.show_control_nearly_full()
            && let Err(error) = self.rotate_show_control()
        {
            self.social.blocked = Some(error.code);
            return;
        }
        // Absorb lifecycle changes first: the job is pinned to the revision it
        // is submitted at, and the scheduler runs right after this call.
        self.poll_health();
        let clock = self.show_control_clock();
        let Some(waiting) = self.social.queue.pop() else {
            return;
        };
        let event = waiting.show_event(clock);
        let trust = trust(waiting.test || self.social.settings.show_simulated);
        match self.submit_show_control_event(event, &trust) {
            Ok(ids) if ids.is_empty() => self.social.queue.filtered += 1,
            Ok(ids) => self.social.queue.running = Some((ids, waiting)),
            Err(error) => {
                if error.code == "JOURNAL_FULL" && self.rotate_show_control().is_ok() {
                    self.social.queue.again(waiting);
                } else {
                    self.social.queue.failed += 1;
                }
                self.social.last_failure = Some(error.code);
            }
        }
    }
    pub(super) fn add_social_overlay(
        &mut self,
        scene_id: &str,
        name: &str,
        definition: Definition,
        layouts: fn(u32) -> Layouts,
    ) -> anyhow::Result<Value> {
        self.idle()?;
        let mut graph = self.graph().clone();
        let order = graph
            .scene(scene_id)?
            .layers
            .iter()
            .map(|l| l.layouts.horizontal.order.max(l.layouts.vertical.order))
            .max()
            .map_or(0, |order| (order + 1).min(31));
        let id = Self::add_overlay_definition(
            &mut graph,
            scene_id,
            name.into(),
            definition,
            layouts(order),
        )?;
        self.sync(graph, self.bindings.clone(), "")?;
        Ok(json!({"source_id":id}))
    }
    fn run_social(&mut self, command: SocialCommand) -> anyhow::Result<Value> {
        match command {
            SocialCommand::Social => {}
            SocialCommand::ConfigureSocial {
                connect,
                show_simulated,
                hide_commands,
            } => {
                let mut settings = self.social.settings.clone();
                (settings.connect, settings.show_simulated) = (connect, show_simulated);
                settings.hide_commands = hide_commands;
                self.social.update(settings)?;
            }
            SocialCommand::AddChatOverlay { scene_id, style } => {
                let chat = chat::Chat::preset(style);
                return self.add_social_overlay(
                    &scene_id,
                    "Chat",
                    Definition::Chat { chat },
                    chat::layouts,
                );
            }
            SocialCommand::SetChatStyle { source_id, style } => {
                let known = self.graph().sources.iter().any(|s| {
                    s.id == source_id && matches!(s.overlay, Some(Definition::Chat { .. }))
                });
                if known && self.style_must_wait() {
                    self.social.styles.insert(source_id, style);
                    return Ok(json!({"pending":true}));
                }
                self.social.styles.remove(&source_id);
                self.set_chat_style(source_id, style)?;
            }
            SocialCommand::ClearSocialChat => {
                self.social.messages.clear();
                self.social.version += 1;
            }
            SocialCommand::AddAlertOverlay { scene_id } => {
                let widget = Widget {
                    kind: WidgetKind::Alert,
                    title: "Alerta".into(),
                    subtitle: String::new(),
                    width: 880,
                    height: 220,
                    background: 0x111e29,
                    accent: 0x33e8b5,
                    color: 0xf4f7fa,
                    opacity: 1.,
                    duration_ms: 6000,
                };
                return self.add_social_overlay(
                    &scene_id,
                    "Alertas",
                    Definition::Widget { widget },
                    chat::alert_layouts,
                );
            }
            SocialCommand::ConfigureSocialAlert {
                kind,
                enabled,
                minimum,
                cooldown_seconds,
                title,
                subtitle,
                entrance,
            } => {
                let mut settings = self.social.settings.clone();
                settings.alerts.insert(
                    kind,
                    alerts::Preference {
                        enabled,
                        minimum,
                        cooldown_seconds,
                        title,
                        subtitle,
                        entrance,
                    },
                );
                self.social.update(settings)?;
                self.social.rules_pending = self.social_alert_source().is_some();
            }
            SocialCommand::ActivateSocialAlerts { source_id } => {
                anyhow::ensure!(self.is_alert_source(&source_id), "ALERT_SOURCE_INVALID");
                self.install_social_rules(&source_id)?;
                self.social.rules_pending = false;
                self.social.last_failure = None;
                self.remember_alerts(Some(source_id))?;
            }
            SocialCommand::DeactivateSocialAlerts => {
                // First the rules: a refusal must leave the queue as it was.
                if self.social_alert_source().is_some()
                    && let Some(parts) = self.show_control_parts()
                {
                    let parts = alerts::merge(Some(parts), vec![], "");
                    if alerts::owns_deck(&parts.deck) && parts.config.rules.is_empty() {
                        self.close_show_control()
                    } else {
                        self.replace_show_control_rules(parts, false)
                    }
                    .map_err(|e| anyhow::anyhow!("{}: {}", e.code, e.message))?;
                }
                self.social.queue.clear();
                self.social.rules_pending = false;
                self.remember_alerts(None)?;
            }
            SocialCommand::TestSocialEvent { event } => {
                let id = self.social.next_id;
                self.social.next_id += 1;
                let now = now_ms();
                let event = TestEvent::build(event, id, now);
                self.receive_social(event, true, now)
                    .map_err(anyhow::Error::msg)?;
            }
        }
        Ok(Value::Null)
    }
    pub(super) fn apply_social(&mut self, command: SocialCommand, origin: &str) -> Value {
        if matches!(command, SocialCommand::Social) {
            return json!({"ok":true,"pid":std::process::id(),"revision":self.revision,"social":self.social_status()});
        }
        // Live events must not invalidate a job already pinned to a revision.
        let live = matches!(
            command,
            SocialCommand::TestSocialEvent { .. } | SocialCommand::ClearSocialChat
        );
        let label = serde_json::to_value(&command).expect("typed command")["op"]
            .as_str()
            .expect("tagged command")
            .to_owned();
        let result = admit_shutdown_mutation(
            &Command::Social(command.clone()),
            self.shutdown_pending,
            self.shutdown_requested,
        )
        .and_then(|()| self.run_social(command));
        match result {
            Ok(result) => {
                // A waiting style changed nothing yet; it counts when applied.
                if !live && result["pending"] != true {
                    self.bump_external_revision();
                    self.last_action = format!("{origin} · {label} · revisión {}", self.revision);
                }
                json!({"ok":true,"pid":std::process::id(),"revision":self.revision,"result":result,"social":self.social_status()})
            }
            Err(error) => {
                let mut reply = command_error(error);
                if let Some(code) = reply["error"]["code"].as_str().map(str::to_owned) {
                    reply["error"]["message"] = json!(explain(&code));
                }
                reply["revision"] = json!(self.revision);
                reply
            }
        }
    }
    pub(super) fn update_overlay_definition(
        &mut self,
        source_id: String,
        definition: Definition,
    ) -> anyhow::Result<()> {
        let reply = self.apply_overlay(
            OverlayCommand::UpdateOverlay {
                source_id,
                definition,
            },
            "Chat y alertas",
        );
        anyhow::ensure!(
            reply["ok"] == true,
            "{}",
            reply["error"]["code"]
                .as_str()
                .unwrap_or("OPERATION_FAILED")
        );
        Ok(())
    }
}
