//! What is on screen now: the phrase being spoken and the settled ones that
//! have not expired. Text lives here only; it never enters `status`.
use serde_json::{Value, json};
use std::collections::VecDeque;

const SETTLED: usize = 3;

struct Phrase {
    text: String,
    at_ms: u64,
}
#[derive(Default)]
pub struct Live {
    settled: VecDeque<Phrase>,
    partial: Option<Phrase>,
    version: u64,
}
impl Live {
    pub fn clear(&mut self) {
        self.settled.clear();
        self.partial = None;
        self.version += 1;
    }
    pub fn hear(&mut self, text: &str, is_final: bool, now_ms: u64) {
        // The Spanish recogniser may open a phrase with the previous one's mark.
        let text = text
            .trim_start_matches(|c: char| c.is_whitespace() || ".,;:!?…".contains(c))
            .trim_end();
        let words = text.chars().any(char::is_alphanumeric);
        if is_final {
            // Settling adds nothing to read, so it does not add time either:
            // it can come seconds after the phrase left the screen.
            let at_ms = self.partial.take().map_or(now_ms, |p| p.at_ms);
            if words {
                self.settled.push_back(Phrase {
                    text: text.into(),
                    at_ms,
                });
                if self.settled.len() > SETTLED {
                    self.settled.pop_front();
                }
            }
        } else if self.partial.as_ref().is_some_and(|p| p.text == text) {
            return;
        } else {
            self.partial = words.then(|| Phrase {
                text: text.into(),
                at_ms: now_ms,
            });
        }
        self.version += 1;
    }
    /// The phrases a source shows, oldest first, and a stamp that changes
    /// whenever they do. Nothing stays longer than `hold_ms` after its last word.
    pub fn view(&self, hold_ms: u64, now_ms: u64) -> (u64, Vec<Value>) {
        let shown: Vec<_> = self
            .settled
            .iter()
            .map(|p| (p, true))
            .chain(self.partial.iter().map(|p| (p, false)))
            .filter(|(p, _)| now_ms.saturating_sub(p.at_ms) < hold_ms)
            .map(|(p, settled)| json!({"text":p.text,"settled":settled}))
            .collect();
        ((self.version + 1) * 8 + shown.len() as u64, shown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn partials_change_in_place_and_settle() {
        let mut live = Live::default();
        live.hear("Hola bien", false, 0);
        live.hear(" Hola, bienvenidos", false, 100);
        let (stamp, shown) = live.view(4000, 100);
        assert_eq!(shown, [json!({"text":"Hola, bienvenidos","settled":false})]);
        live.hear("Hola, bienvenidos", false, 200);
        assert_eq!(
            live.view(4000, 200).0,
            stamp,
            "same text, nothing to redraw"
        );
        live.hear("Hola, bienvenidos.", true, 300);
        let (next, shown) = live.view(4000, 300);
        assert_ne!(next, stamp);
        assert_eq!(shown, [json!({"text":"Hola, bienvenidos.","settled":true})]);
        live.hear(", ¿seguimos?", false, 350);
        assert_eq!(live.view(4000, 350).1[1]["text"], "¿seguimos?");
        live.hear(".", true, 400);
        assert_eq!(
            live.view(4000, 400).1.len(),
            1,
            "a lone mark is not a phrase"
        );
    }
    #[test]
    fn nothing_outlives_its_time_and_expiry_changes_the_stamp() {
        let mut live = Live::default();
        live.hear("uno", true, 0);
        live.hear("dos", true, 3000);
        live.hear("tres", false, 3500);
        let (before, shown) = live.view(4000, 3500);
        assert_eq!(shown.len(), 3);
        let (after, shown) = live.view(4000, 4000);
        assert_eq!(shown.len(), 2);
        assert_ne!(before, after);
        assert!(live.view(4000, 7500).1.is_empty());
        live.hear("tres.", true, 9000);
        assert!(live.view(4000, 9000).1.is_empty(), "settled after leaving");
        live.clear();
        assert!(live.view(4000, 3500).1.is_empty());
    }
}
