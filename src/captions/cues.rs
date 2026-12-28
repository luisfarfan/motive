//! Recognised words → subtitle files on a recording's own clock.
use serde::Deserialize;

pub const LINE_CHARS: usize = 42;
const CUE_CHARS: usize = LINE_CHARS * 2;
const MAX_CUE_MS: u64 = 6_000;
const PAUSE_MS: u64 = 700;
/// A cue stays a little after its last word, never into the next cue.
const LINGER_MS: u64 = 400;

/// One recognised word on the system clock, in nanoseconds.
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub start_ns: u64,
    pub end_ns: u64,
    pub text: String,
}
/// A stretch of the recording without pauses, from its own video packets.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
pub struct Segment {
    pub start_us: i64,
    pub end_us: i64,
    /// System time of the file's second zero while this stretch was written.
    pub origin_us: i64,
}
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Timeline {
    pub segments: Vec<Segment>,
    /// Too many pauses to describe; later words are left out, not misplaced.
    pub overflow: bool,
}
impl Timeline {
    pub fn duration_ms(&self) -> u64 {
        self.segments
            .last()
            .map_or(0, |s| ((s.end_us - s.origin_us).max(0) / 1000) as u64)
    }
    /// When a word is heard in the file; `None` if it was said before it
    /// started, while it was paused or after it ended.
    fn place<'a>(&self, word: &'a Word) -> Option<Placed<'a>> {
        let (start, end) = (word.start_ns as i64 / 1000, word.end_ns as i64 / 1000);
        let middle = start + (end - start) / 2;
        let (index, segment) = self
            .segments
            .iter()
            .enumerate()
            .rev()
            .find(|(_, s)| (s.start_us..=s.end_us).contains(&middle))?;
        let file = |t: i64| {
            ((t.clamp(segment.start_us, segment.end_us) - segment.origin_us).max(0) / 1000) as u64
        };
        Some(Placed {
            start_ms: file(start),
            end_ms: file(end).max(file(start) + 1),
            segment: index,
            text: &word.text,
        })
    }
}
struct Placed<'a> {
    start_ms: u64,
    end_ms: u64,
    segment: usize,
    text: &'a str,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Cue {
    pub start_ms: u64,
    pub end_ms: u64,
    pub lines: Vec<String>,
}

/// Joins the recogniser's pieces ("Hola", ", ", "bienvenidos ") into words.
/// Only spaces separate them; a new result always starts a new word.
pub fn words(pieces: impl IntoIterator<Item = Word>) -> Vec<Word> {
    let mut result: Vec<Word> = vec![];
    let mut open = false;
    for piece in pieces {
        let text = piece.text.trim();
        if text.is_empty() {
            open = false;
            continue;
        }
        let mark = !text.chars().any(char::is_alphanumeric);
        let joined = open && !piece.text.starts_with(char::is_whitespace);
        match result.last_mut() {
            // A lone mark belongs to the word before it, whatever the spacing.
            Some(last) if joined || mark => {
                last.text.push_str(text);
                if !mark {
                    last.end_ns = piece.end_ns.max(last.end_ns);
                }
            }
            None if mark => {}
            _ => result.push(Word {
                text: text.into(),
                ..piece.clone()
            }),
        }
        open = !piece.text.ends_with(char::is_whitespace);
    }
    // The English recogniser starts a phrase's first word where the previous
    // phrase ended, silence included. Its end is exact, so it sets the start.
    for word in &mut result {
        let longest = (120 + 70 * word.text.chars().count() as u64).min(1_200) * 1_000_000;
        word.start_ns = word.start_ns.max(word.end_ns.saturating_sub(longest));
    }
    result
}

fn wrap(words: &[&str]) -> Vec<String> {
    let mut lines: Vec<String> = vec![];
    for word in words {
        match lines.last_mut() {
            Some(line) if line.chars().count() + 1 + word.chars().count() <= LINE_CHARS => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.push((*word).into()),
        }
    }
    lines
}

pub fn cues(words: &[Word], timeline: &Timeline) -> Vec<Cue> {
    let mut placed: Vec<_> = words
        .iter()
        .filter_map(|word| timeline.place(word))
        .collect();
    placed.sort_by_key(|word| word.start_ms);
    let mut groups: Vec<Vec<Placed>> = vec![];
    for word in placed {
        let continues = groups.last().is_some_and(|group| {
            let (first, last) = (&group[0], &group[group.len() - 1]);
            let texts: Vec<_> = group.iter().map(|w| w.text).chain([word.text]).collect();
            let gap = word.start_ms.saturating_sub(last.end_ms);
            // «Hola.» alone would flash by: a short sentence keeps its company.
            let sentence = last.text.ends_with(['.', '?', '!', '…'])
                && (gap >= 300 || last.end_ms - first.start_ms >= 1000);
            word.segment == last.segment
                && gap < PAUSE_MS
                && word.end_ms.saturating_sub(first.start_ms) <= MAX_CUE_MS
                && texts.iter().map(|t| t.chars().count() + 1).sum::<usize>() <= CUE_CHARS
                && wrap(&texts).len() <= 2
                && !sentence
        });
        if continues {
            groups.last_mut().expect("checked above").push(word);
        } else {
            groups.push(vec![word]);
        }
    }
    let limit = timeline.duration_ms();
    let starts: Vec<u64> = groups.iter().map(|group| group[0].start_ms).collect();
    groups
        .iter()
        .enumerate()
        .map(|(index, group)| {
            let start_ms = group[0].start_ms;
            let next = starts.get(index + 1).copied().unwrap_or(u64::MAX);
            let spoken = group[group.len() - 1].end_ms;
            let end = (spoken + LINGER_MS).min(next).min(limit.max(spoken));
            Cue {
                start_ms,
                end_ms: end.max(start_ms + 1),
                lines: wrap(&group.iter().map(|w| w.text).collect::<Vec<_>>()),
            }
        })
        .collect()
}

fn clock(ms: u64, separator: char) -> String {
    let (s, ms) = (ms / 1000, ms % 1000);
    format!(
        "{:02}:{:02}:{:02}{separator}{ms:03}",
        s / 3600,
        s / 60 % 60,
        s % 60
    )
}
pub fn srt(cues: &[Cue]) -> String {
    cues.iter()
        .enumerate()
        .map(|(i, cue)| {
            format!(
                "{}\n{} --> {}\n{}\n\n",
                i + 1,
                clock(cue.start_ms, ','),
                clock(cue.end_ms, ','),
                cue.lines.join("\n")
            )
        })
        .collect()
}
pub fn vtt(cues: &[Cue], language: &str) -> String {
    let mut text = format!("WEBVTT\nLanguage: {language}\n\n");
    for cue in cues {
        let body = cue
            .lines
            .join("\n")
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        text += &format!(
            "{} --> {}\n{body}\n\n",
            clock(cue.start_ms, '.'),
            clock(cue.end_ms, '.')
        );
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    fn word(start_ms: u64, end_ms: u64, text: &str) -> Word {
        Word {
            start_ns: start_ms * 1_000_000,
            end_ns: end_ms * 1_000_000,
            text: text.into(),
        }
    }
    /// Starts at 10 s of system time, paused from 14 s to 20 s, ends at 25 s.
    fn paused() -> Timeline {
        let segment = |start: i64, end: i64, origin: i64| Segment {
            start_us: start * 1_000_000,
            end_us: end * 1_000_000,
            origin_us: origin * 1_000_000,
        };
        Timeline {
            segments: vec![segment(10, 14, 10), segment(20, 25, 16)],
            overflow: false,
        }
    }
    #[test]
    fn pieces_of_both_recognisers_become_words() {
        let spanish = words([
            word(0, 420, "Hola"),
            word(510, 510, ", "),
            word(510, 1350, "bienvenidos "),
            word(1350, 1470, "al"),
            word(1500, 1500, "."),
        ]);
        let texts: Vec<_> = spanish.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(texts, ["Hola,", "bienvenidos", "al."]);
        assert_eq!(spanish[0].end_ns, 420_000_000);
        let english = words([
            word(0, 240, "Hello"),
            word(240, 540, " and"),
            word(600, 700, " so"),
        ]);
        assert_eq!(english.len(), 3);
        assert!(words([word(0, 1, "."), word(1, 2, "  ")]).is_empty());
    }
    #[test]
    fn a_first_word_stretched_over_silence_starts_near_its_end() {
        let heard = words([word(5_000, 6_800, "If"), word(6_800, 7_000, " you")]);
        assert_eq!(heard[0], word(6_540, 6_800, "If"));
        assert_eq!(heard[1], word(6_800, 7_000, "you"));
    }
    #[test]
    fn times_follow_the_recording_across_a_pause() {
        let said = [
            word(9_000, 9_500, "antes"),
            word(11_000, 11_500, "uno"),
            word(16_000, 16_500, "pausa"),
            word(21_000, 21_500, "dos"),
            word(26_000, 26_500, "después"),
        ];
        let cues = cues(&said, &paused());
        assert_eq!(cues.len(), 2);
        assert_eq!(
            (cues[0].start_ms, cues[0].lines[0].as_str()),
            (1_000, "uno")
        );
        assert_eq!(
            (cues[1].start_ms, cues[1].lines[0].as_str()),
            (5_000, "dos")
        );
        assert_eq!(paused().duration_ms(), 9_000);
    }
    #[test]
    fn a_pause_splits_a_phrase_and_a_short_greeting_does_not_stand_alone() {
        let cues = cues(
            &[
                word(13_600, 13_990, "cero"),
                word(20_010, 20_400, "después."),
                word(22_000, 22_100, "Hola."),
                word(22_110, 22_600, "Bienvenidos."),
                word(22_650, 23_400, "Hoy"),
            ],
            &paused(),
        );
        let lines: Vec<_> = cues.iter().map(|cue| cue.lines[0].as_str()).collect();
        assert_eq!(lines, ["cero", "después.", "Hola. Bienvenidos. Hoy"]);
        assert!(cues[0].end_ms <= cues[1].start_ms);
    }
    #[test]
    fn a_word_cut_by_the_edge_stays_inside_the_file() {
        let cues = cues(&[word(24_800, 25_100, "fin")], &paused());
        assert_eq!((cues[0].start_ms, cues[0].end_ms), (8_800, 9_000));
        assert!(super::cues(&[word(1, 2, "x")], &Timeline::default()).is_empty());
    }
    #[test]
    fn cues_are_short_ordered_and_never_overlap() {
        let said: Vec<_> = (0..200)
            .map(|i| {
                word(
                    10_000 + i * 20,
                    10_015 + i * 20,
                    if i % 30 == 29 { "final." } else { "palabra" },
                )
            })
            .collect();
        let cues = cues(&said, &paused());
        assert!(cues.len() > 5);
        for cue in &cues {
            assert!(cue.lines.len() <= 2 && cue.end_ms > cue.start_ms);
            assert!(cue.lines.iter().all(|l| l.chars().count() <= LINE_CHARS));
        }
        assert!(cues.windows(2).all(|w| w[0].end_ms <= w[1].start_ms));
    }
    #[test]
    fn a_very_long_word_still_gets_a_line() {
        let long = "x".repeat(120);
        let cues = cues(&[word(11_000, 12_000, &long)], &paused());
        assert_eq!(cues[0].lines, [long]);
    }
    #[test]
    fn files_use_their_own_clock_and_escape_markup() {
        let cues = [Cue {
            start_ms: 3_723_004,
            end_ms: 3_724_000,
            lines: vec!["a <b> & c".into(), "d".into()],
        }];
        assert_eq!(
            srt(&cues),
            "1\n01:02:03,004 --> 01:02:04,000\na <b> & c\nd\n\n"
        );
        assert_eq!(
            vtt(&cues, "es-MX"),
            "WEBVTT\nLanguage: es-MX\n\n01:02:03.004 --> 01:02:04.000\na &lt;b&gt; &amp; c\nd\n\n"
        );
    }
}
