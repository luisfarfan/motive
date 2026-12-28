//! What MOTIVE keeps of one MOTIVE Connect event. Connect already validated the
//! text; it is checked again here because it ends on a public picture.
use super::alerts::Kind;
use motive_show_control::{
    alerts::{one_line, shorten},
    model::Scalar,
};
use serde::Deserialize;
use std::collections::BTreeMap;

pub const MAX_AUTHOR_CHARS: usize = 32;
pub const MAX_MESSAGE_CHARS: usize = 280;

/// Unknown fields are tolerated: Connect may add some within schema 1.
#[derive(Deserialize)]
struct WireEvent {
    seq: u64,
    event_id: String,
    provider: String,
    #[serde(default)]
    viewer: Option<WireViewer>,
    received_at_ms: u64,
    payload: WirePayload,
    provenance: WireProvenance,
}
#[derive(Deserialize)]
struct WireViewer {
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    anonymous: bool,
}
#[derive(Deserialize)]
struct WireProvenance {
    simulated: bool,
}
#[derive(Deserialize)]
#[serde(tag = "kind")]
enum WirePayload {
    #[serde(rename = "chat.message")]
    Chat { text: String },
    #[serde(rename = "follow")]
    Follow {},
    #[serde(rename = "subscription")]
    Subscription {
        #[serde(default)]
        tier: Option<String>,
        #[serde(default)]
        cumulative_months: Option<u32>,
        gifted: bool,
        #[serde(default)]
        message: String,
    },
    #[serde(rename = "subscription.gift")]
    SubscriptionGift {
        #[serde(default)]
        tier: Option<String>,
        count: u32,
    },
    #[serde(rename = "gift.virtual")]
    VirtualGift {
        gift_name: String,
        count: u32,
        #[serde(default)]
        unit: Option<String>,
        #[serde(default)]
        unit_value_each: Option<u64>,
        #[serde(default)]
        message: String,
    },
    #[serde(rename = "bits")]
    Bits {
        bits: u64,
        #[serde(default)]
        message: String,
    },
    #[serde(other)]
    Other,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Body {
    Chat {
        text: String,
    },
    Alert {
        kind: Kind,
        fields: BTreeMap<String, Scalar>,
    },
    /// A kind this version does not present. It is still confirmed to Connect.
    Ignored,
}
#[derive(Clone, Debug, PartialEq)]
pub struct SocialEvent {
    pub seq: u64,
    pub id: String,
    pub provider: String,
    pub viewer: String,
    pub received_at_ms: u64,
    pub simulated: bool,
    pub body: Body,
}

/// Characters that can hide, reorder or break text on screen. Same list as
/// Connect's `sanitize_text`, plus newlines: every string here is one line.
fn forbidden(c: char) -> bool {
    matches!(c,
        '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200B}' | '\u{200E}' | '\u{200F}'
        | '\u{2060}' | '\u{FEFF}' | '\u{00AD}' | '\u{E0000}'..='\u{E007F}')
}
/// Combining marks stacked on one letter can cover the lines around it.
fn combining(c: char) -> bool {
    matches!(c, '\u{0300}'..='\u{036F}' | '\u{0483}'..='\u{0489}' | '\u{1AB0}'..='\u{1AFF}'
        | '\u{1DC0}'..='\u{1DFF}' | '\u{20D0}'..='\u{20FF}' | '\u{FE20}'..='\u{FE2F}')
}
pub fn clean(text: &str, max_chars: usize) -> String {
    // Work on a bounded prefix: Connect allows much longer text than a line.
    let text: String = text
        .chars()
        .take(max_chars.saturating_mul(4))
        .filter(|c| !forbidden(*c))
        .collect();
    let mut stacked = 0;
    let text: String = one_line(&text)
        .chars()
        .filter(|c| {
            stacked = if combining(*c) { stacked + 1 } else { 0 };
            stacked <= 2
        })
        .collect();
    shorten(&text, max_chars)
}
/// Alert widgets draw with OBS FreeType, which has no colour glyphs: an emoji
/// would be an empty box, so it is left out there. Chat draws with CoreText.
fn plain(text: &str, max_chars: usize) -> String {
    let text: String = text
        .chars()
        .filter(|c| {
            !matches!(*c, '\u{1F000}'..='\u{1FFFF}' | '\u{2600}'..='\u{27BF}'
                | '\u{FE00}'..='\u{FE0F}' | '\u{200D}' | '\u{20E3}')
        })
        .collect();
    clean(&text, max_chars)
}
pub fn provider_name(provider: &str) -> &str {
    match provider {
        "twitch" => "Twitch",
        "youtube" => "YouTube",
        "kick" => "Kick",
        "tiktok" => "TikTok",
        "simulator" => "Simulador",
        "motive" => "Prueba",
        _ => "Otra plataforma",
    }
}

pub fn parse(value: serde_json::Value) -> Result<SocialEvent, serde_json::Error> {
    let event: WireEvent = serde_json::from_value(value)?;
    let anonymous = event.viewer.as_ref().is_none_or(|viewer| viewer.anonymous);
    let name = event
        .viewer
        .map(|viewer| viewer.display_name)
        .unwrap_or_default();
    let raw = if anonymous || clean(&name, MAX_AUTHOR_CHARS).is_empty() {
        "Anónimo".to_owned()
    } else {
        name
    };
    let alert = |kind, extra: Vec<(&str, Scalar)>| {
        let mut fields = BTreeMap::from([
            (
                "viewer".to_owned(),
                Scalar::String(match plain(&raw, MAX_AUTHOR_CHARS) {
                    name if name.is_empty() => "Anónimo".into(),
                    name => name,
                }),
            ),
            (
                "provider".to_owned(),
                Scalar::String(provider_name(&event.provider).into()),
            ),
        ]);
        fields.extend(extra.into_iter().map(|(k, v)| (k.to_owned(), v)));
        Body::Alert { kind, fields }
    };
    let text = |s: &str| Scalar::String(plain(s, MAX_MESSAGE_CHARS));
    let int = |n: u64| Scalar::Int(i64::try_from(n).unwrap_or(i64::MAX));
    let tier = |t: Option<String>| {
        t.map(|t| ("tier", Scalar::String(plain(&t, 32))))
            .into_iter()
    };
    let body = match event.payload {
        WirePayload::Chat { text } => match clean(&text, MAX_MESSAGE_CHARS) {
            text if text.is_empty() => Body::Ignored,
            text => Body::Chat { text },
        },
        WirePayload::Follow {} => alert(Kind::Follow, vec![]),
        // The person who paid is announced by `subscription.gift`; announcing
        // each receiver too would repeat one gift many times.
        WirePayload::Subscription { gifted: true, .. } => Body::Ignored,
        WirePayload::Subscription {
            tier: t,
            cumulative_months,
            message,
            ..
        } => {
            let mut fields = vec![("message", text(&message))];
            fields.extend(tier(t));
            if let Some(months) = cumulative_months {
                fields.push(("months", int(months.into())));
                fields.push(("amount", int(months.into())));
            }
            alert(Kind::Subscription, fields)
        }
        WirePayload::SubscriptionGift { tier: t, count } => {
            let mut fields = vec![("count", int(count.into())), ("amount", int(count.into()))];
            fields.extend(tier(t));
            alert(Kind::GiftSub, fields)
        }
        WirePayload::VirtualGift {
            gift_name,
            count,
            unit,
            unit_value_each,
            message,
        } => {
            let mut fields = vec![
                ("item", Scalar::String(plain(&gift_name, 48))),
                ("count", int(count.into())),
                ("message", text(&message)),
            ];
            if let Some(unit) = unit {
                fields.push(("unit", Scalar::String(plain(&unit, 24))));
            }
            // Without a published unit value the total is unknown, not zero.
            if let Some(each) = unit_value_each {
                fields.push(("amount", int(each.saturating_mul(count.into()))));
            }
            alert(Kind::Gift, fields)
        }
        WirePayload::Bits { bits, message } => alert(
            Kind::Bits,
            vec![("amount", int(bits)), ("message", text(&message))],
        ),
        WirePayload::Other => Body::Ignored,
    };
    Ok(SocialEvent {
        seq: event.seq,
        id: event.event_id,
        viewer: clean(&raw, MAX_AUTHOR_CHARS),
        provider: event.provider,
        received_at_ms: event.received_at_ms,
        simulated: event.provenance.simulated,
        body,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn wire(viewer: Value, payload: Value) -> SocialEvent {
        parse(
            json!({"schema_version":1,"event_id":"0190-a","seq":7,"provider":"twitch",
            "channel_id":"c","session_id":"s","viewer":viewer,"kind":payload["kind"],
            "received_at_ms":5,"payload":payload,"semantics":{"future":true},
            "provenance":{"source":"simulator","simulated":true}}),
        )
        .unwrap()
    }
    fn fields(event: &SocialEvent) -> &BTreeMap<String, Scalar> {
        match &event.body {
            Body::Alert { fields, .. } => fields,
            other => panic!("{other:?}"),
        }
    }
    #[test]
    fn chat_is_one_clean_bounded_line_and_markup_stays_text() {
        let event = wire(
            json!({"display_name":"Ana\u{202E}","anonymous":false}),
            json!({"kind":"chat.message","text":"<b>hola</b>\n\u{200B}{viewer} 👩‍🚀"}),
        );
        assert_eq!(event.viewer, "Ana");
        assert_eq!(
            event.body,
            Body::Chat {
                text: "<b>hola</b> {viewer} 👩‍🚀".into()
            }
        );
        let long = clean(&"x".repeat(9000), MAX_MESSAGE_CHARS);
        assert_eq!(long.chars().count(), MAX_MESSAGE_CHARS);
        assert!(long.ends_with('…'));
        assert_eq!(
            clean(&format!("a{}b", "\u{0301}".repeat(50)), 80)
                .chars()
                .count(),
            4
        );
        let blank = json!({"kind":"chat.message","text":" \u{200B}\n "});
        assert_eq!(wire(json!(null), blank).body, Body::Ignored);
    }
    #[test]
    fn amounts_are_only_present_when_the_platform_states_them() {
        let viewer = json!({"display_name":"Leo 🎉","anonymous":false});
        let gift = json!({"kind":"gift.virtual","gift_id":"g","gift_name":"Rosa","count":5});
        let event = wire(viewer.clone(), gift.clone());
        assert_eq!(fields(&event)["viewer"], Scalar::String("Leo".into()));
        assert_eq!(fields(&event)["count"], Scalar::Int(5));
        assert!(!fields(&event).contains_key("amount"));
        let mut priced = gift;
        priced["unit_value_each"] = json!(10);
        assert_eq!(
            fields(&wire(viewer.clone(), priced))["amount"],
            Scalar::Int(50)
        );
        let bits = json!({"kind":"bits","bits":u64::MAX,"message":"x"});
        assert_eq!(fields(&wire(viewer, bits))["amount"], Scalar::Int(i64::MAX));
    }
    #[test]
    fn anonymous_gifted_and_unknown_kinds() {
        let hidden = json!({"display_name":"Nombre real","anonymous":true});
        let event = wire(hidden, json!({"kind":"follow"}));
        assert_eq!(event.viewer, "Anónimo");
        assert_eq!(fields(&event)["viewer"], Scalar::String("Anónimo".into()));
        for payload in [
            json!({"kind":"subscription","gifted":true}),
            json!({"kind":"raid","viewers":4}),
        ] {
            assert_eq!(wire(json!(null), payload).body, Body::Ignored);
        }
    }
}
