//! Alert text for `Action::PresentAlert`.
//!
//! A template is written by the person who configures the rule. Its tokens are
//! filled in exactly once, from the bounded fields of the admitted event, so
//! text typed by a viewer can never introduce another token or a control code.
use crate::model::{Error, Event, Scalar, validate_text};
use serde::{Deserialize, Serialize};

pub const MAX_TITLE_CHARS: usize = 160;
pub const MAX_SUBTITLE_CHARS: usize = 256;
/// The only event fields a template may name.
pub const TOKENS: [&str; 9] = [
    "viewer", "provider", "amount", "count", "item", "unit", "message", "months", "tier",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertKind {
    Alert,
}
/// Complete alert widget as the core stores it; never a patch.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AlertDefinition {
    pub kind: AlertKind,
    pub title: String,
    pub subtitle: String,
    pub width: u32,
    pub height: u32,
    pub background: u32,
    pub accent: u32,
    pub color: u32,
    pub opacity: f32,
    pub duration_ms: u32,
}
impl AlertDefinition {
    /// The same widget with this text, wrapped for its own proportions. The
    /// renderer scales a block down to fit, so one long line would be tiny.
    pub fn with_text(&self, title: &str, subtitle: &str) -> Self {
        let inner = self.width as f32 * 0.88;
        let height = self.height as f32;
        let columns =
            |share: f32, limit: f32| ((inner / (height * share).min(limit) * 1.9) as usize).max(12);
        Self {
            title: wrap(title, columns(0.29, 48.), 2, MAX_TITLE_CHARS),
            subtitle: wrap(subtitle, columns(0.19, 30.), 3, MAX_SUBTITLE_CHARS),
            ..self.clone()
        }
    }
}

fn pieces(template: &str) -> Result<Vec<(bool, &str)>, Error> {
    let invalid = || {
        Error::new(
            "INVALID_ALERT_TEMPLATE",
            "Alert templates accept only the documented {tokens}",
        )
    };
    let mut out = Vec::new();
    let mut rest = template;
    while let Some(start) = rest.find(['{', '}']) {
        if rest.as_bytes()[start] == b'}' {
            return Err(invalid());
        }
        let end = start + rest[start..].find('}').ok_or_else(invalid)?;
        let token = &rest[start + 1..end];
        if !TOKENS.contains(&token) {
            return Err(invalid());
        }
        out.push((false, &rest[..start]));
        out.push((true, token));
        rest = &rest[end + 1..];
    }
    out.push((false, rest));
    Ok(out)
}
pub fn validate_template(template: &str, max_chars: usize) -> Result<(), Error> {
    validate_length(template, max_chars)?;
    pieces(template).map(|_| ())
}
pub(crate) fn validate_length(text: &str, max_chars: usize) -> Result<(), Error> {
    validate_text(text, 4096)?;
    if text.chars().count() > max_chars {
        return Err(Error::new(
            "ALERT_TEXT_LIMIT",
            "Alert title or subtitle is too long",
        ));
    }
    Ok(())
}
/// One pass over the template; a field the event lacks becomes empty text.
pub(crate) fn render(template: &str, event: &Event, max_chars: usize) -> Result<String, Error> {
    let mut out = String::new();
    for (token, text) in pieces(template)? {
        if !token {
            out.push_str(text);
            continue;
        }
        match event.field(text) {
            Some(Scalar::String(value)) => out.push_str(&value),
            Some(Scalar::Int(value)) => out.push_str(&value.to_string()),
            Some(Scalar::Bool(_)) | None => {}
        }
    }
    Ok(shorten(&one_line(&out), max_chars))
}
/// Every run of whitespace or control characters becomes one space.
pub fn one_line(text: &str) -> String {
    text.split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}
pub fn shorten(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.into();
    }
    let mut short: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    short.truncate(short.trim_end().len());
    short.push('…');
    short
}
fn wrap(text: &str, columns: usize, max_lines: usize, max_chars: usize) -> String {
    let text = shorten(&one_line(text), max_chars);
    let mut lines: Vec<String> = Vec::new();
    for word in text.split(' ') {
        let mut word: Vec<char> = word.chars().collect();
        while !word.is_empty() {
            let used = lines.last().map_or(0, |line| line.chars().count());
            if used > 0 && used + 1 + word.len() <= columns {
                let line = lines.last_mut().unwrap();
                line.push(' ');
                line.extend(word.drain(..));
            } else {
                // A word longer than a whole line is split, never overflowed.
                let take = word.len().min(columns);
                lines.push(word.drain(..take).collect());
            }
        }
    }
    if lines.len() > max_lines {
        lines.truncate(max_lines);
        let last = lines.last_mut().unwrap();
        *last = format!("{}…", shorten(last, columns - 1).trim_end_matches('…'));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Payload;
    use std::collections::BTreeMap;

    fn event(fields: &[(&str, Scalar)]) -> Event {
        Event {
            schema_version: 1,
            id: "e1".into(),
            origin: "motive.connect".into(),
            timestamp_ms: 1,
            correlation_id: "e1".into(),
            external_id: None,
            simulated: false,
            payload: Payload::CustomEvent {
                name: "connect.gift".into(),
                fields: fields
                    .iter()
                    .map(|(k, v)| ((*k).into(), v.clone()))
                    .collect::<BTreeMap<_, _>>(),
            },
        }
    }
    #[test]
    fn templates_accept_only_known_tokens() {
        assert!(validate_template("{viewer} envió {count} × {item}", 160).is_ok());
        for bad in ["{origin}", "{", "}", "{viewer", "{{viewer}}", "{ viewer }"] {
            assert_eq!(
                validate_template(bad, 160).unwrap_err().code,
                "INVALID_ALERT_TEMPLATE",
                "{bad}"
            );
        }
        assert_eq!(
            validate_template(&"x".repeat(161), 160).unwrap_err().code,
            "ALERT_TEXT_LIMIT"
        );
    }
    #[test]
    fn viewer_text_is_inserted_once_and_never_expanded() {
        let event = event(&[
            ("viewer", Scalar::String("{message}\n{amount}".into())),
            ("message", Scalar::String("secreto".into())),
            ("count", Scalar::Int(3)),
        ]);
        assert_eq!(
            render("{viewer} · {count} {item}", &event, 160).unwrap(),
            "{message} {amount} · 3"
        );
    }
    #[test]
    fn long_text_wraps_to_the_widget_and_is_cut_visibly() {
        assert_eq!(wrap("uno dos tres", 7, 2, 160), "uno dos\ntres");
        assert_eq!(wrap("aaaaaaaaaa", 4, 3, 160), "aaaa\naaaa\naa");
        let cut = wrap(&"palabra ".repeat(40), 20, 2, 160);
        assert_eq!(cut.lines().count(), 2);
        assert!(cut.ends_with('…'));
        assert!(cut.lines().all(|line| line.chars().count() <= 20));
        assert_eq!(wrap("", 20, 2, 160), "");
    }
}
