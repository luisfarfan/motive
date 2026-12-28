//! Alert preferences and their translation to Show Control. The rules decide;
//! this file only writes them and paces the events that reach them.
use super::event::{Body, SocialEvent};
use crate::core::show_control::ConfigurationParts;
use motive_show_control::{
    actions::{Action, Animation, AnimationKind, Easing},
    alerts::{MAX_SUBTITLE_CHARS, MAX_TITLE_CHARS, validate_template},
    deck::{ButtonTarget, Deck, DeckButton, DeckGroup, DeckIcon},
    model::{Event, Payload, Scalar, validate_id},
    runtime::{BusyPolicy, Comparison, Condition, Config, FailurePolicy, Rule},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    time::{Duration, Instant},
};

pub const ORIGIN: &str = "motive.connect";
const PREFIX: &str = "social-";
const DECK: &str = "social";
const QUEUE: usize = 50;
/// An alert older than this would surprise more than it would thank.
const PATIENCE: Duration = Duration::from_secs(120);
const ATTEMPTS: u8 = 3;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Follow,
    Subscription,
    GiftSub,
    Bits,
    Gift,
}
impl Kind {
    pub const ALL: [Self; 5] = [
        Self::Follow,
        Self::Subscription,
        Self::GiftSub,
        Self::Bits,
        Self::Gift,
    ];
    pub fn id(self) -> &'static str {
        match self {
            Self::Follow => "follow",
            Self::Subscription => "subscription",
            Self::GiftSub => "gift_sub",
            Self::Bits => "bits",
            Self::Gift => "gift",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Follow => "Seguidores",
            Self::Subscription => "Suscripciones",
            Self::GiftSub => "Suscripciones regaladas",
            Self::Bits => "Bits",
            Self::Gift => "Regalos",
        }
    }
    /// What `minimum` compares; `None` when the kind has no quantity.
    pub fn quantity(self) -> Option<&'static str> {
        match self {
            Self::Follow => None,
            Self::Subscription => Some("meses acumulados"),
            Self::GiftSub => Some("suscripciones"),
            Self::Bits => Some("Bits"),
            Self::Gift => Some("valor total en monedas de la plataforma"),
        }
    }
    fn event_name(self) -> String {
        format!("connect.{}", self.id())
    }
}
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Entrance {
    None,
    Fade,
    #[default]
    Slide,
    Scale,
}
impl Entrance {
    fn animation(self) -> Option<Animation> {
        let (kind, easing) = match self {
            Self::None => return None,
            Self::Fade => (AnimationKind::FadeIn, Easing::Linear),
            Self::Slide => (AnimationKind::SlideIn, Easing::EaseOut),
            Self::Scale => (AnimationKind::ScaleIn, Easing::EaseOut),
        };
        Some(Animation {
            kind,
            easing,
            duration_ms: 450,
            distance: 160.,
            scale_from: 0.7,
        })
    }
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Preference {
    pub enabled: bool,
    /// 0 accepts every event, also one whose quantity is unknown.
    pub minimum: u32,
    pub cooldown_seconds: u32,
    pub title: String,
    pub subtitle: String,
    pub entrance: Entrance,
}
impl Preference {
    fn new(kind: Kind) -> Self {
        let (title, subtitle) = match kind {
            Kind::Follow => ("¡Gracias, {viewer}!", "Te sigue en {provider}"),
            Kind::Subscription => ("{viewer} se suscribió", "{message}"),
            Kind::GiftSub => (
                "{viewer} regaló {count} suscripciones",
                "Gracias por apoyar en {provider}",
            ),
            Kind::Bits => ("{viewer} envió {amount} Bits", "{message}"),
            Kind::Gift => ("{viewer} envió {item} × {count}", "{message}"),
        };
        Self {
            enabled: true,
            minimum: 0,
            cooldown_seconds: 0,
            title: title.into(),
            subtitle: subtitle.into(),
            entrance: Entrance::default(),
        }
    }
    pub fn validate(&self, kind: Kind) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.cooldown_seconds <= 3600
                && self.minimum <= 10_000_000
                && (self.minimum == 0 || kind.quantity().is_some()),
            "INVALID_ALERT_SETTINGS"
        );
        anyhow::ensure!(!self.title.trim().is_empty(), "INVALID_ALERT_TEMPLATE");
        for (text, limit) in [
            (&self.title, MAX_TITLE_CHARS),
            (&self.subtitle, MAX_SUBTITLE_CHARS),
        ] {
            validate_template(text, limit).map_err(|e| anyhow::anyhow!("{}", e.code))?;
        }
        Ok(())
    }
}
pub type Preferences = BTreeMap<Kind, Preference>;
pub fn defaults() -> Preferences {
    Kind::ALL
        .map(|kind| (kind, Preference::new(kind)))
        .into_iter()
        .collect()
}

pub fn is_social_rule(rule: &Rule) -> bool {
    rule.id.starts_with(PREFIX)
}
pub fn rules(preferences: &Preferences, source_id: &str) -> Vec<Rule> {
    preferences
        .iter()
        .map(|(kind, preference)| {
            let mut conditions = vec![
                Condition::Equals {
                    field: "name".into(),
                    value: Scalar::String(kind.event_name()),
                },
                Condition::Equals {
                    field: "origin".into(),
                    value: Scalar::String(ORIGIN.into()),
                },
                Condition::AuthorizedOrigin,
            ];
            if preference.minimum > 0 {
                conditions.push(Condition::Numeric {
                    field: "amount".into(),
                    comparison: Comparison::GreaterEqual,
                    value: preference.minimum.into(),
                });
            }
            Rule {
                id: format!("{PREFIX}{}", kind.id()),
                enabled: preference.enabled,
                event_kind: "motive.custom_event".into(),
                priority: 5,
                conditions,
                actions: vec![Action::PresentAlert {
                    source_id: source_id.into(),
                    title: preference.title.clone(),
                    subtitle: preference.subtitle.clone(),
                    animation: preference.entrance.animation(),
                }],
                cooldown_ms: u64::from(preference.cooldown_seconds) * 1000,
                debounce_ms: 0,
                timeout_ms: 10_000,
                busy_policy: BusyPolicy::Reject,
                failure_policy: FailurePolicy::Stop,
            }
        })
        .collect()
}
/// The same configuration with our rules replaced. Every other rule, button
/// and variable stays as the person left it.
pub(in crate::core) fn merge(
    current: Option<ConfigurationParts>,
    social: Vec<Rule>,
    source_id: &str,
) -> ConfigurationParts {
    let mut parts = current.unwrap_or_else(|| ConfigurationParts {
        config: Config {
            schema_version: 1,
            rules: vec![],
            variables: BTreeMap::new(),
            queue_capacity: 32,
            rate_limit: 20,
            rate_window_ms: 1000,
            max_actions_per_event: 8,
        },
        deck: own_deck(source_id),
    });
    parts.config.rules.retain(|rule| !is_social_rule(rule));
    parts.config.rules.extend(social);
    if owns_deck(&parts.deck) {
        parts.deck = own_deck(source_id);
    }
    parts
}
/// Show Control needs a deck; without the person's own, ours has one button.
pub fn owns_deck(deck: &Deck) -> bool {
    deck.id == DECK
}
fn own_deck(source_id: &str) -> Deck {
    Deck {
        schema_version: 1,
        id: DECK.into(),
        name: "Chat y alertas".into(),
        groups: vec![DeckGroup {
            id: "alerts".into(),
            label: "Alertas".into(),
            order: 0,
        }],
        buttons: vec![DeckButton {
            id: "social-hide-alert".into(),
            group_id: "alerts".into(),
            label: "Ocultar alerta".into(),
            icon: DeckIcon::Stop,
            order: 0,
            enabled: true,
            shortcut: None,
            cooldown_ms: 0,
            sensitive: false,
            target: ButtonTarget::Overlay {
                source_ref: source_id.into(),
                show: false,
            },
        }],
    }
}

pub struct Waiting {
    pub event: SocialEvent,
    /// Sent by the test button, so allowed on air without the simulation setting.
    pub test: bool,
    since: Instant,
    attempts: u8,
}
impl Waiting {
    /// The Show Control event for this attempt. A retry is a new event there.
    pub fn show_event(&self, now_ms: u64) -> Event {
        let id = if validate_id(&self.event.id).is_ok() && self.event.id.len() <= 100 {
            self.event.id.clone()
        } else {
            format!("connect-{}", self.event.seq)
        };
        let id = match self.attempts {
            0 => id,
            n => format!("{id}.r{n}"),
        };
        let (name, fields) = match &self.event.body {
            Body::Alert { kind, fields } => (kind.event_name(), fields.clone()),
            _ => ("connect.none".into(), BTreeMap::new()),
        };
        Event {
            schema_version: 1,
            correlation_id: id.clone(),
            id,
            origin: ORIGIN.into(),
            timestamp_ms: now_ms,
            external_id: None,
            simulated: self.event.simulated,
            payload: Payload::CustomEvent { name, fields },
        }
    }
}
/// Order and pacing of alerts. It never decides whether one deserves to appear.
#[derive(Default)]
pub struct Queue {
    waiting: VecDeque<Waiting>,
    pub running: Option<(Vec<u64>, Waiting)>,
    pub raised: u64,
    pub filtered: u64,
    pub overflowed: u64,
    pub expired: u64,
    pub failed: u64,
}
impl Queue {
    pub fn len(&self) -> usize {
        self.waiting.len()
    }
    /// `false` when the queue is full and the event was dropped.
    pub fn push(&mut self, event: SocialEvent, test: bool) -> bool {
        if self.waiting.len() >= QUEUE {
            self.overflowed += 1;
            return false;
        }
        self.waiting.push_back(Waiting {
            event,
            test,
            since: Instant::now(),
            attempts: 0,
        });
        true
    }
    pub fn front(&mut self) -> Option<&Waiting> {
        while self
            .waiting
            .front()
            .is_some_and(|w| w.since.elapsed() > PATIENCE)
        {
            self.waiting.pop_front();
            self.expired += 1;
        }
        self.waiting.front()
    }
    pub fn back(&self) -> Option<&Waiting> {
        self.waiting.back()
    }
    pub fn drop_back(&mut self) {
        self.waiting.pop_back();
    }
    pub fn pop(&mut self) -> Option<Waiting> {
        self.waiting.pop_front()
    }
    /// Nothing reached the screen and the cause was momentary: keep its turn.
    pub fn again(&mut self, mut waiting: Waiting) {
        waiting.attempts += 1;
        if waiting.attempts < ATTEMPTS {
            self.waiting.push_front(waiting);
        } else {
            self.failed += 1;
        }
    }
    pub fn clear(&mut self) {
        self.waiting.clear();
        self.running = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn follow(seq: u64) -> SocialEvent {
        SocialEvent {
            seq,
            id: format!("evento {seq}"),
            provider: "twitch".into(),
            viewer: "Ana".into(),
            received_at_ms: 0,
            simulated: false,
            body: Body::Alert {
                kind: Kind::Follow,
                fields: BTreeMap::new(),
            },
        }
    }
    #[test]
    fn default_rules_are_accepted_by_show_control_with_and_without_a_deck() {
        let parts = merge(None, rules(&defaults(), "source-9"), "source-9");
        crate::core::show_control::validate_bindings(parts.config.clone(), &parts.deck).unwrap();
        assert_eq!(parts.config.rules.len(), Kind::ALL.len());
        let mut mine = parts.config.rules[0].clone();
        mine.id = "mine".into();
        let mut own = parts.clone();
        own.config.rules.push(mine);
        own.deck.id = "matchday".into();
        let deck = own.deck.clone();
        let merged = merge(Some(own), rules(&defaults(), "source-2"), "source-2");
        assert_eq!(merged.deck, deck);
        assert_eq!(merged.config.rules.len(), Kind::ALL.len() + 1);
        assert_eq!(merged.config.rules[0].id, "mine");
        assert!(merge(Some(merged), vec![], "x").config.rules.len() == 1);
    }
    #[test]
    fn minimum_cooldown_and_switch_become_rule_fields() {
        let mut preferences = defaults();
        let bits = preferences.get_mut(&Kind::Bits).unwrap();
        (bits.minimum, bits.cooldown_seconds, bits.enabled) = (100, 30, false);
        let rules = rules(&preferences, "s");
        let bits = rules.iter().find(|r| r.id == "social-bits").unwrap();
        assert!(!bits.enabled && bits.cooldown_ms == 30_000);
        assert!(matches!(
            bits.conditions.last(),
            Some(Condition::Numeric { value: 100, .. })
        ));
    }
    #[test]
    fn preferences_reject_meaningless_values() {
        let ok = Preference::new(Kind::Follow);
        ok.validate(Kind::Follow).unwrap();
        for bad in [
            Preference {
                minimum: 5,
                ..ok.clone()
            },
            Preference {
                cooldown_seconds: 3601,
                ..ok.clone()
            },
            Preference {
                title: " ".into(),
                ..ok.clone()
            },
            Preference {
                title: "{token}".into(),
                ..ok.clone()
            },
        ] {
            assert!(bad.validate(Kind::Follow).is_err());
        }
    }
    #[test]
    fn the_queue_is_ordered_bounded_and_gives_up_after_three_attempts() {
        let mut queue = Queue::default();
        for seq in 0..60 {
            queue.push(follow(seq), false);
        }
        assert_eq!((queue.len(), queue.overflowed), (50, 10));
        let mut first = queue.pop().unwrap();
        assert_eq!(first.show_event(1).id, "connect-0");
        for id in ["connect-0.r1", "connect-0.r2"] {
            queue.again(first);
            first = queue.pop().unwrap();
            assert_eq!(first.show_event(1).id, id);
        }
        queue.again(first);
        assert_eq!((queue.failed, queue.front().unwrap().event.seq), (1, 1));
    }
}
