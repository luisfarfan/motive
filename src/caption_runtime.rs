//! Live captions on the one Production owner, once per UI heartbeat.
//! Nothing here waits: recognition runs on its own thread and its results are
//! collected on a channel.
use super::{
    Command, Production, admit_shutdown_mutation,
    audio::AudioSource,
    captions::{
        CaptionCommand, LANGUAGES, Settings, check_language,
        cues::{self, Timeline, Word},
        explain,
        live::Live,
        recognizer::{self, Event, Recognizer, now_ns},
    },
    command_error, data_dir,
    output::{OutputKind, OutputTarget},
    overlays::{
        Definition,
        caption::{self, Caption},
    },
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    io::Write,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, TryRecvError},
    time::{Duration, Instant},
};

const SILENT_NS: u64 = 3_000_000_000;
/// The last phrase can settle just after the recogniser says it is done.
const SETTLE: Duration = Duration::from_millis(700);
const CLOSE_LIMIT: Duration = Duration::from_secs(5);
const DELAYS: usize = 50;

struct Session {
    recognizer: Recognizer,
    language: String,
    engine: Option<String>,
    /// End of the last settled result, on the system clock.
    settled_ns: u64,
    /// The phrase still changing, kept for a file that cannot wait for it.
    tail: Vec<Word>,
    started_ns: u64,
    stopping: Option<Instant>,
}
struct Closing {
    timeline: Timeline,
    until_ns: u64,
    since: Instant,
    flushed: Option<Instant>,
}
/// One recording and what was said while captions were on.
struct Take {
    path: PathBuf,
    language: String,
    words: Vec<Word>,
    closing: Option<Closing>,
}
pub(super) struct State {
    settings: Settings,
    settings_unreadable: bool,
    enabled: bool,
    error: Option<String>,
    session: Option<Session>,
    listening_to: Option<String>,
    live: Live,
    takes: Vec<Take>,
    last_file: Option<Value>,
    delays: [VecDeque<u64>; 2],
    languages: BTreeMap<String, String>,
    scan: Option<Receiver<Event>>,
    scanned: Option<Instant>,
    install: Option<(String, Receiver<Event>)>,
    install_error: Option<String>,
    observed: Option<Instant>,
}
impl State {
    pub(super) fn load(directory: &Path) -> Self {
        let (settings, settings_unreadable) = Settings::load(directory);
        Self {
            settings,
            settings_unreadable,
            enabled: false,
            error: None,
            session: None,
            listening_to: None,
            live: Live::default(),
            takes: vec![],
            last_file: None,
            delays: Default::default(),
            languages: BTreeMap::new(),
            scan: None,
            scanned: None,
            install: None,
            install_error: None,
            observed: None,
        }
    }
    /// A recording's files are still being finished; closing waits for them.
    pub(super) fn busy(&self) -> bool {
        !self.takes.is_empty()
    }
    fn check_languages(&mut self) {
        let fresh = self
            .scanned
            .is_some_and(|at| at.elapsed() < Duration::from_secs(10));
        if self.scan.is_none() && !fresh {
            self.scan = Some(recognizer::languages(&LANGUAGES.map(|l| l.0)));
        }
    }
    fn listen(&mut self, input: Option<&str>) {
        if self.listening_to.as_deref() != input {
            recognizer::select_input(input);
            self.listening_to = input.map(str::to_owned);
        }
    }
    fn start_session(&mut self) -> anyhow::Result<()> {
        self.session = Some(Session {
            recognizer: Recognizer::start(&self.settings.language)?,
            language: self.settings.language.clone(),
            engine: None,
            settled_ns: 0,
            tail: vec![],
            started_ns: now_ns(),
            stopping: None,
        });
        Ok(())
    }
    /// Keeps the unsettled words for open recordings, then lets go.
    fn drop_session(&mut self) {
        self.listen(None);
        self.live.clear();
        if let Some(session) = self.session.take() {
            for take in &mut self.takes {
                take.words.extend(session.tail.iter().cloned());
            }
        }
    }
    fn fail(&mut self, code: &str) {
        self.enabled = false;
        self.error = Some(code.into());
        self.drop_session();
    }
    fn poll_languages(&mut self) {
        while let Some(scan) = &self.scan {
            match scan.try_recv() {
                Ok(Event::Languages(found)) => {
                    self.languages = found;
                    self.scanned = Some(Instant::now());
                }
                Ok(_) => {}
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => self.scan = None,
            }
        }
        while let Some((_, events)) = &self.install {
            match events.try_recv() {
                Ok(Event::Installed(code)) => {
                    self.install_error = Some(code).filter(|code| !code.is_empty());
                }
                Ok(_) => {}
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.install = None;
                    self.scanned = None;
                    self.check_languages();
                }
            }
        }
    }
    fn poll_session(&mut self) {
        while let Some(session) = &mut self.session {
            let event = match session.recognizer.events.try_recv() {
                Ok(event) => event,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => Event::Closed,
            };
            match event {
                Event::Ready(engine) => session.engine = Some(engine),
                Event::Result(heard) => {
                    let end = session.recognizer.time_of(heard.end);
                    let words = session.recognizer.words(&heard);
                    let text = heard.text();
                    // Counted from the voice itself: until the first text of a
                    // phrase, and from its last word until it settles.
                    let mut spoken = words
                        .iter()
                        .filter(|w| w.text.chars().any(char::is_alphanumeric));
                    let since = if heard.is_final {
                        spoken.next_back().map(|word| word.end_ns)
                    } else {
                        spoken
                            .next()
                            .filter(|_| session.tail.is_empty())
                            .map(|word| word.start_ns)
                    };
                    if let Some(since) = since {
                        let delays = &mut self.delays[usize::from(heard.is_final)];
                        delays.push_back(now_ns().saturating_sub(since) / 1_000_000);
                        if delays.len() > DELAYS {
                            delays.pop_front();
                        }
                    }
                    if heard.is_final {
                        session.tail.clear();
                        session.settled_ns = session.settled_ns.max(end);
                        for take in &mut self.takes {
                            take.words.extend(cues::words(words.iter().cloned()));
                        }
                    } else {
                        session.tail = cues::words(words);
                    }
                    if session.stopping.is_none() {
                        self.live.hear(&text, heard.is_final, now_ns() / 1_000_000);
                    }
                }
                Event::Flushed => {
                    for take in &mut self.takes {
                        if let Some(closing) = &mut take.closing {
                            closing.flushed.get_or_insert_with(Instant::now);
                        }
                    }
                    if session.stopping.is_some() {
                        // Give the last phrase its moment, then stop.
                        let late = CLOSE_LIMIT.saturating_sub(SETTLE);
                        let at = Instant::now().checked_sub(late);
                        session.stopping = session.stopping.min(at).or(session.stopping);
                    }
                }
                Event::Failed(code) => self.fail(&code),
                Event::Closed => self.fail("CAPTIONS_RECOGNITION_FAILED"),
                Event::Languages(_) | Event::Installed(_) => {}
            }
        }
        let Some(session) = &self.session else {
            return;
        };
        if session.recognizer.behind() {
            self.fail("CAPTIONS_OVERLOADED");
        } else if session
            .stopping
            .is_some_and(|since| since.elapsed() >= CLOSE_LIMIT)
        {
            self.drop_session();
        }
    }
    /// Writes the files of recordings whose last words are in. Returns whether
    /// the recordings folder changed.
    fn finish_takes(&mut self) -> bool {
        let session = self.session.as_ref();
        let ready = |take: &Take| {
            take.closing.as_ref().is_some_and(|closing| {
                session.is_none_or(|session| {
                    let settled = session.settled_ns + 300_000_000 >= closing.until_ns;
                    closing
                        .flushed
                        .is_some_and(|at| settled || at.elapsed() >= SETTLE)
                        || closing.since.elapsed() >= CLOSE_LIMIT
                })
            })
        };
        let mut changed = false;
        let mut index = 0;
        while index < self.takes.len() {
            if !ready(&self.takes[index]) {
                index += 1;
                continue;
            }
            let mut take = self.takes.remove(index);
            // Words after the end of the recording are left out by its clock.
            if let Some(session) = session {
                take.words.extend(session.tail.iter().cloned());
            }
            let result = take.write();
            changed |= result["state"] == "written";
            self.last_file = Some(result);
        }
        changed
    }
}
impl Take {
    fn write(self) -> Value {
        let timeline = self.closing.expect("closed take").timeline;
        let recording = self.path.file_name().unwrap_or_default().to_string_lossy();
        let cues = cues::cues(&self.words, &timeline);
        let mut report = json!({"recording":recording,"state":"no_speech","cues":cues.len(),
            "incomplete":timeline.overflow,"code":null});
        if cues.is_empty() {
            return report;
        }
        let files = [
            ("srt", cues::srt(&cues)),
            ("vtt", cues::vtt(&cues, &self.language)),
        ];
        report["state"] = json!("written");
        for (extension, text) in files {
            if write_new(&self.path.with_extension(extension), text.as_bytes()).is_err() {
                report["state"] = json!("failed");
                report["code"] = json!("CAPTIONS_FILE_FAILED");
            }
        }
        report
    }
}
/// Whole or not at all, and never over a file that was already there.
fn write_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(bytes).inspect_err(|_| {
        let _ = std::fs::remove_file(path);
    })
}
fn median(values: &VecDeque<u64>) -> Option<u64> {
    let mut sorted: Vec<_> = values.iter().copied().collect();
    sorted.sort_unstable();
    sorted.get(sorted.len() / 2).copied()
}

impl Production {
    /// The chosen input, or the first microphone when none was chosen.
    fn caption_input(&self) -> Result<String, &'static str> {
        let inputs = &self.audio_mixer.inputs;
        match &self.captions.settings.input_id {
            Some(id) => inputs
                .iter()
                .find(|input| input.id == *id)
                .ok_or("CAPTIONS_INPUT_MISSING"),
            None => inputs
                .iter()
                .find(|input| matches!(input.source, AudioSource::Microphone { .. }))
                .ok_or("CAPTIONS_INPUT_REQUIRED"),
        }
        .map(|input| input.id.clone())
    }
    /// Identifier and name of every input the panel can offer.
    pub fn caption_inputs(&self) -> Vec<(String, String)> {
        let inputs = self.audio_mixer.inputs.iter();
        inputs.map(|i| (i.id.clone(), i.name.clone())).collect()
    }
    /// Asked by whoever opens the panel; the answer arrives in `status`.
    pub fn check_caption_languages(&mut self) {
        self.captions.check_languages();
    }
    pub fn captions_status(&self) -> Value {
        let captions = &self.captions;
        let input = self.caption_input();
        let session = captions.session.as_ref();
        let quiet = session.is_some_and(|s| {
            let heard = s.recognizer.last_audio_ns().max(s.started_ns);
            now_ns().saturating_sub(heard) > SILENT_NS
        });
        let phase = match session {
            Some(s) if s.stopping.is_some() => "stopping",
            Some(_) if input.is_err() => "no_audio",
            Some(s) if s.engine.is_none() => "starting",
            Some(_) if quiet => "no_audio",
            Some(_) => "listening",
            None if captions.error.is_some() => "error",
            None => "off",
        };
        let code = captions
            .error
            .as_deref()
            .or(input.as_ref().err().copied().filter(|_| captions.enabled))
            .or(captions
                .settings_unreadable
                .then_some("CAPTIONS_SETTINGS_INVALID"));
        let input = input.ok().and_then(|id| {
            let input = self.audio_mixer.input(&id).ok()?;
            Some(json!({"id":input.id,"name":input.name,"muted":input.muted}))
        });
        let languages: Vec<_> = LANGUAGES
            .iter()
            .map(|(id, name)| {
                let known = captions.languages.get(*id).map(String::as_str);
                let model = match known {
                    None if captions.scan.is_some() => "checking",
                    None => "not_checked",
                    Some("not_installed") => "not_installed",
                    Some("unsupported") => "unsupported",
                    Some(_) => "installed",
                };
                json!({"id":id,"name":name,"model":model})
            })
            .collect();
        let sources: Vec<_> = self
            .graph()
            .sources
            .iter()
            .filter_map(|s| match &s.overlay {
                Some(Definition::Caption { caption }) => {
                    Some(json!({"source_id":s.id,"name":s.name,"style":caption.style,
                    "on_screen":self.engine.caption_visible(&s.id)}))
                }
                _ => None,
            })
            .collect();
        json!({"enabled":captions.enabled,"phase":phase,"code":code,"message":code.map(explain),
            "on_device":true,"language":captions.settings.language,"input_id":captions.settings.input_id,
            "input":input,"engine":session.and_then(|s|s.engine.as_ref()),"languages":languages,
            "sources":sources,
            "delay_ms":{"first_text":median(&captions.delays[0]),"settled":median(&captions.delays[1])},
            "dropped_blocks":Recognizer::dropped_blocks(),
            "recording":{"captioned":captions.takes.iter().any(|t|t.closing.is_none()),
                "finishing":captions.takes.iter().any(|t|t.closing.is_some()),"last":captions.last_file},
            "install":{"language":captions.install.as_ref().map(|i|&i.0),"code":captions.install_error,
                "message":captions.install_error.as_deref().map(explain)}})
    }
    /// Called at the start of every heartbeat, outside command application.
    pub(super) fn poll_captions(&mut self) {
        self.captions.poll_languages();
        if (self.shutdown_pending || self.shutdown_requested) && self.captions.takes.is_empty() {
            self.captions.enabled = false;
            self.captions.drop_session();
            return;
        }
        let stopping = self
            .captions
            .session
            .as_ref()
            .is_some_and(|s| s.stopping.is_some());
        if self.captions.session.is_some() && !stopping {
            let input = self.caption_input().ok();
            self.captions.listen(input.as_deref());
        }
        self.captions.poll_session();
        self.follow_recording(false);
        if self.captions.finish_takes() {
            self.recordings.rescan();
        }
        self.push_captions();
    }
    /// Opens a take for a new recording and closes it when the file is done.
    /// `now` is asked before a new start, which forgets the previous clock.
    pub(super) fn follow_recording(&mut self, now: bool) {
        let output = &self.outputs.recording;
        if self.captions.enabled
            && output.native_busy
            && output.kind == Some(OutputKind::Recording)
            && let Some(path) = output.path.as_deref().map(Path::new)
            && let Some(session) = &self.captions.session
            && !self.captions.takes.iter().any(|take| take.path == path)
        {
            self.captions.takes.push(Take {
                path: path.into(),
                language: session.language.clone(),
                words: vec![],
                closing: None,
            });
            self.captions.observed = Some(Instant::now());
        }
        let due = now
            || self
                .captions
                .observed
                .is_none_or(|at| at.elapsed() >= Duration::from_millis(200));
        if !due || self.captions.takes.iter().all(|t| t.closing.is_some()) {
            return;
        }
        self.captions.observed = Some(Instant::now());
        if self
            .engine
            .output_observation(OutputTarget::Recording)
            .state
            != 0
        {
            return;
        }
        let timeline = self.engine.recording_timeline();
        let until_ns = timeline
            .segments
            .last()
            .map_or(0, |segment| segment.end_us.max(0) as u64 * 1000);
        if let Some(session) = &self.captions.session {
            session.recognizer.flush(until_ns);
        }
        for take in &mut self.captions.takes {
            if take.closing.is_none() {
                take.closing = Some(Closing {
                    timeline: timeline.clone(),
                    until_ns,
                    since: Instant::now(),
                    flushed: None,
                });
            }
        }
    }
    /// Sends each caption source its text when it differs from what it shows,
    /// which also covers expiry and recreated or restyled sources.
    fn push_captions(&mut self) {
        let now = now_ns() / 1_000_000;
        for source in &self
            .project
            .graph
            .as_ref()
            .expect("validated graph")
            .sources
        {
            let Some(Definition::Caption { caption }) = &source.overlay else {
                continue;
            };
            let hold = u64::from(caption.hold_seconds) * 1000;
            let (stamp, segments) = self.captions.live.view(hold, now);
            if self.engine.caption_stamp(&source.id) == Some(stamp) {
                continue;
            }
            // A failure keeps the old stamp, so the next heartbeat tries again.
            self.engine
                .update_caption(&source.id, &json!({"stamp":stamp,"segments":segments}));
        }
    }
    fn set_captions(&mut self, enabled: bool) -> anyhow::Result<()> {
        if !enabled {
            self.captions.enabled = false;
            self.captions.error = None;
            self.captions.live.clear();
            if self.captions.takes.is_empty() {
                self.captions.drop_session();
            } else if let Some(session) = &mut self.captions.session
                && session.stopping.is_none()
            {
                // The recording keeps the phrase being said right now.
                session.recognizer.flush(now_ns());
                session.stopping = Some(Instant::now());
            }
            return Ok(());
        }
        if self.captions.enabled {
            return Ok(());
        }
        anyhow::ensure!(self.captions.session.is_none(), "CAPTIONS_STOPPING");
        let input = self.caption_input().map_err(anyhow::Error::msg)?;
        self.captions.start_session()?;
        self.captions.listen(Some(&input));
        self.captions.enabled = true;
        self.captions.error = None;
        self.captions.delays = Default::default();
        Ok(())
    }
    fn run_captions(&mut self, command: CaptionCommand) -> anyhow::Result<Value> {
        match command {
            CaptionCommand::Captions => {}
            CaptionCommand::ConfigureCaptions { input_id, language } => {
                if let Some(id) = &input_id {
                    anyhow::ensure!(self.audio_mixer.input(id).is_ok(), "CAPTIONS_INPUT_MISSING");
                }
                let settings = Settings {
                    input_id,
                    language,
                    ..Settings::default()
                };
                settings.save(&data_dir())?;
                let relisten = settings.language != self.captions.settings.language;
                self.captions.settings = settings;
                self.captions.settings_unreadable = false;
                self.captions.error = None;
                if relisten && self.captions.enabled {
                    self.captions.drop_session();
                    if let Err(error) = self.captions.start_session() {
                        self.captions.enabled = false;
                        return Err(error);
                    }
                }
            }
            CaptionCommand::SetCaptions { enabled } => self.set_captions(enabled)?,
            CaptionCommand::AddCaptionOverlay { scene_id, style } => {
                return self.add_social_overlay(
                    &scene_id,
                    "Subtítulos",
                    Definition::Caption {
                        caption: Caption::preset(style),
                    },
                    caption::layouts,
                );
            }
            CaptionCommand::SetCaptionStyle { source_id, style } => {
                let caption = self
                    .graph()
                    .sources
                    .iter()
                    .find(|s| s.id == source_id)
                    .and_then(|s| match &s.overlay {
                        Some(Definition::Caption { caption }) => Some(caption.restyled(style)),
                        _ => None,
                    })
                    .ok_or_else(|| anyhow::anyhow!("CAPTION_SOURCE_INVALID"))?;
                self.update_overlay_definition(source_id, Definition::Caption { caption })?;
            }
            CaptionCommand::InstallCaptionLanguage { language } => {
                check_language(&language)?;
                anyhow::ensure!(self.captions.install.is_none(), "CAPTIONS_INSTALL_BUSY");
                self.captions.install_error = None;
                self.captions.install = Some((language.clone(), recognizer::install(&language)));
            }
        }
        Ok(Value::Null)
    }
    pub(super) fn apply_captions(&mut self, command: CaptionCommand, origin: &str) -> Value {
        if matches!(command, CaptionCommand::Captions) {
            self.captions.check_languages();
            return json!({"ok":true,"pid":std::process::id(),"revision":self.revision,"captions":self.captions_status()});
        }
        let label = serde_json::to_value(&command).expect("typed command")["op"]
            .as_str()
            .expect("tagged command")
            .to_owned();
        let result = admit_shutdown_mutation(
            &Command::Caption(command.clone()),
            self.shutdown_pending,
            self.shutdown_requested,
        )
        .and_then(|()| self.run_captions(command));
        match result {
            Ok(result) => {
                self.bump_external_revision();
                self.last_action = format!("{origin} · {label} · revisión {}", self.revision);
                json!({"ok":true,"pid":std::process::id(),"revision":self.revision,"result":result,"captions":self.captions_status()})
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::captions::cues::Segment;

    fn take(path: PathBuf, words: Vec<Word>) -> Take {
        Take {
            path,
            language: "es-MX".into(),
            words,
            closing: Some(Closing {
                timeline: Timeline {
                    segments: vec![Segment {
                        start_us: 5_000_000,
                        end_us: 9_000_000,
                        origin_us: 5_000_000,
                    }],
                    overflow: false,
                },
                until_ns: 9_000_000_000,
                since: Instant::now(),
                flushed: None,
            }),
        }
    }
    #[test]
    fn files_go_beside_the_recording_and_never_replace_one() {
        let directory =
            std::env::temp_dir().join(format!("motive-caption-take-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("motive-12.mp4");
        let word = Word {
            start_ns: 6_000_000_000,
            end_ns: 6_500_000_000,
            text: "Hola.".into(),
        };
        let report = take(path.clone(), vec![word.clone()]).write();
        assert_eq!(
            (&report["state"], &report["cues"]),
            (&json!("written"), &json!(1))
        );
        assert!(!report.to_string().contains("Hola"));
        let srt = std::fs::read_to_string(directory.join("motive-12.srt")).unwrap();
        assert_eq!(srt, "1\n00:00:01,000 --> 00:00:01,750\nHola.\n\n");
        let again = take(
            path,
            vec![Word {
                text: "Otra".into(),
                ..word
            }],
        )
        .write();
        assert_eq!(again["code"], "CAPTIONS_FILE_FAILED");
        assert_eq!(
            std::fs::read_to_string(directory.join("motive-12.srt")).unwrap(),
            srt
        );
        let silent = take(directory.join("motive-13.mkv"), vec![]).write();
        assert_eq!(silent["state"], "no_speech");
        assert!(!directory.join("motive-13.srt").exists());
        std::fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn the_delay_shown_is_the_middle_one() {
        assert_eq!(median(&VecDeque::new()), None);
        assert_eq!(median(&VecDeque::from([900, 100, 300])), Some(300));
    }
}
