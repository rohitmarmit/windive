//! The tray app's decisions, OS-neutral and tested on any OS: the model
//! choices, the settings file (never a key), which apps the picker offers,
//! the brain's environment, and the readable form of a run's output lines.
//! The Win32 window code lives in `win::tray`.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use windive_client_core::protocol::Mode;

use crate::winlist::{self, RawWindow};

/// One model choice in Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Provider {
    /// What Settings shows.
    pub label: &'static str,
    /// The brain's vendor prefix (`vendor:model`).
    pub vendor: &'static str,
    /// The model when the user does not name one (src/windive/first_model.py
    /// STATIC_DEFAULTS, kept in step with it).
    pub default_model: &'static str,
    /// The environment variable the brain reads the key from; None: no key.
    pub key_env: Option<&'static str>,
    /// Where the planner runs, for the first-run screen.
    pub runs: &'static str,
}

pub const PROVIDERS: [Provider; 7] = [
    Provider {
        label: "Demo (no key, nothing leaves this PC)",
        vendor: "fake",
        default_model: "demo",
        key_env: None,
        runs: "a scripted demo model on this PC: it plans every request as a dry run",
    },
    Provider {
        label: "OpenRouter",
        vendor: "openrouter",
        default_model: "anthropic/claude-haiku-5.5",
        key_env: Some("OPENROUTER_API_KEY"),
        runs: "OpenRouter, which passes it to the model you name",
    },
    Provider {
        label: "OpenAI",
        vendor: "openai",
        default_model: "gpt-6-luna",
        key_env: Some("OPENAI_API_KEY"),
        runs: "OpenAI",
    },
    Provider {
        label: "Anthropic",
        vendor: "anthropic",
        default_model: "claude-haiku-5-5",
        key_env: Some("ANTHROPIC_API_KEY"),
        runs: "Anthropic",
    },
    Provider {
        label: "Google Gemini",
        vendor: "gemini",
        default_model: "gemini-3.1-flash-lite",
        key_env: Some("GEMINI_API_KEY"),
        runs: "Google",
    },
    Provider {
        label: "Ollama (a model on this PC)",
        vendor: "ollama",
        default_model: "qwen3-vl:4b-instruct",
        key_env: None,
        runs: "Ollama on this PC; nothing leaves it",
    },
    Provider {
        label: "LM Studio (a model on this PC)",
        vendor: "lmstudio",
        default_model: "qwen/qwen3-vl-4b",
        key_env: None,
        runs: "LM Studio's local server on this PC (start it in LM Studio); nothing leaves it",
    },
];

pub fn provider(vendor: &str) -> &'static Provider {
    PROVIDERS.iter().find(|p| p.vendor == vendor).unwrap_or(&PROVIDERS[0])
}

/// The modes the app offers. Drive (the real mouse and keyboard) is left out
/// until it has a consent screen and has run on a real desktop
/// (runner.rs TODO(drive)).
pub const MODES: [(Mode, &str); 4] = [
    (Mode::DryRun, "Dry run: show what it would do, touch nothing"),
    (Mode::Background, "Background: act inside one app, pointer stays put"),
    (Mode::Drive, "Drive: uses your mouse and keyboard (asks first)"),
    (Mode::Guide, "Guide: explain and point, never act"),
];

/// The question before Drive mode first uses the person's mouse and
/// keyboard: what happens, how to take over, how to stop.
pub fn drive_question(app: Option<&str>) -> String {
    let where_ = match app {
        Some(name) => format!("in {name} (clicks and keys anywhere else are refused)"),
        None => "anywhere on your screen".into(),
    };
    format!(
        "Drive mode moves your real mouse pointer and types with your keyboard {where_}.\n\n\
         While it works:\n\
         \u{2022} Leave the mouse and keyboard alone. Touching either takes over: WinDive stops what it was doing.\n\
         \u{2022} Press Esc twice, or Stop, to stop everything.\n\
         \u{2022} Steps WinDive's safety check holds still ask you first.\n\n\
         Let WinDive use your mouse and keyboard? It asks again if you change the mode or the app, or restart it."
    )
}

/// A speech-to-text choice for push to talk (the brain's `stt` spec).
#[derive(Debug, PartialEq)]
pub struct Voice {
    pub label: &'static str,
    /// The brain's `--stt` spec.
    pub stt: &'static str,
    /// The key it needs, kept in Credential Manager like the planner's.
    pub key_env: Option<&'static str>,
    /// Where the recording goes, in words for the Settings note.
    pub runs: &'static str,
}

/// The default, `off`, sends no audio anywhere: the user picks a speech
/// service before anything they say leaves the mic.
///
/// On-device models are the brain's (audio/local_speech.py), each pinned to a
/// revision and checked against its hashes. Canary is left out: its pinned
/// Hugging Face revision was removed upstream (December 2026). Parakeet is
/// pinned to the export that replaced its own.
pub const VOICES: [Voice; 5] = [
    Voice {
        label: "Off: type requests only",
        stt: "off",
        key_env: None,
        runs: "",
    },
    Voice {
        label: "On this PC: Parakeet (fastest, about 670 MB; English and 24 European languages)",
        stt: "parakeet:v3",
        key_env: None,
        runs: "Parakeet, run by WinDive's brain on this PC; nothing leaves it",
    },
    Voice {
        label: "On this PC: Whisper small (one download, about 250 MB)",
        stt: "whisper:small",
        key_env: None,
        runs: "Whisper small, run by WinDive's brain on this PC; nothing leaves it",
    },
    Voice {
        label: "On this PC: Whisper turbo (more accurate, about 1.1 GB)",
        stt: "whisper:turbo",
        key_env: None,
        runs: "Whisper turbo, run by WinDive's brain on this PC; nothing leaves it",
    },
    Voice {
        label: "OpenAI speech to text (uses an OpenAI key)",
        stt: "openai:gpt-4o-mini-transcribe",
        key_env: Some("OPENAI_API_KEY"),
        runs: "OpenAI (gpt-4o-mini-transcribe), only while you hold the talk keys",
    },
];

/// Hold to talk, let go to send. The same keys as the Mac app's default.
pub const TALK_KEYS: &str = "Ctrl+Space";

pub fn voice(stt: &str) -> &'static Voice {
    VOICES.iter().find(|v| v.stt == stt).unwrap_or(&VOICES[0])
}

/// What the picker shows for "no app": the whole screen.
pub const WHOLE_SCREEN: &str = "Whole screen";

/// The app's settings, in `~/.windive/windows-app.json`. Keys are never
/// here: they live in Windows Credential Manager (`win::credentials`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// `Provider::vendor`.
    pub vendor: String,
    /// The model name; empty: the provider's default.
    pub model: String,
    /// Mode::as_str of the last mode picked.
    pub mode: String,
    /// The last app picked (an executable name), or empty for the whole screen.
    pub app: String,
    /// Set once the first-run screen was saved.
    pub set_up: bool,
    /// Push to talk's speech-to-text (`Voice::stt`); `off` by default.
    pub voice: String,
    /// Who acts on hands-free requests: a `BRAINS` id ("" WinDive's own
    /// planner, "claude-code" the person's Claude Code).
    pub brain: String,
    /// How WinDive answers: a `REPLIES` id ("both", "speak", "show", "off").
    pub replies: String,
    /// Show WinDive's own cursor where it acts.
    pub cursor: bool,
    /// Claude Code's model: a `CLAUDE_MODELS` id ("" its own default).
    pub claude_model: String,
}

/// Claude Code's models: the id passed as `claude --model` ("" none: the
/// person's own default), and the label.
pub const CLAUDE_MODELS: [(&str, &str); 4] = [
    ("", "Claude: your default model"),
    ("opus", "Claude Opus (smartest)"),
    ("sonnet", "Claude Sonnet (faster)"),
    ("haiku", "Claude Haiku (fastest)"),
];

/// How WinDive answers: the id saved in `Settings::replies`, and its label.
pub const REPLIES: [(&str, &str); 4] = [
    ("both", "Speak and show text"),
    ("show", "Show text only"),
    ("speak", "Speak only"),
    ("off", "No replies"),
];

impl Settings {
    /// Replies are spoken aloud.
    pub fn speaks(&self) -> bool {
        matches!(self.replies.as_str(), "both" | "speak")
    }

    /// Hands-free goes to Gemini Live.
    pub fn live(&self) -> bool {
        self.brain == GEMINI_LIVE
    }

    /// Replies are written on the screen.
    pub fn shows(&self) -> bool {
        matches!(self.replies.as_str(), "both" | "show")
    }
}

/// Hands-free brains: the id saved in `Settings::brain`, and its label.
pub const BRAINS: [(&str, &str); 3] = [
    ("", "WinDive's planner (the model in Settings)"),
    (CLAUDE_CODE, "Claude Code (your own Claude plan)"),
    (GEMINI_LIVE, "Gemini Live: sees video, acts as you talk"),
];
pub const CLAUDE_CODE: &str = "claude-code";
/// Live mode: Gemini Live hears the microphone and watches the screen as
/// video, and acts while the person talks. Needs a Gemini key.
pub const GEMINI_LIVE: &str = "gemini-live";
/// The fast yes/no checker Live uses, on the same Gemini key.
pub const LIVE_DECIDER: &str = "gemini:gemini-decision-2";

/// Said when Gemini Live is picked without a Gemini key.
pub const NO_GEMINI_KEY: &str = "Gemini Live needs a Gemini API key: pick Gemini as the provider in Settings once, \
     paste the key (free at https://aistudio.google.com/apikey), then pick your planner again if you like.";

/// Said when Claude Code is picked but not installed.
pub const NO_CLAUDE: &str = "Claude Code is not installed (no claude on PATH). Install it from \
     https://claude.com/claude-code and sign in once in a terminal, or pick WinDive's planner as the brain.";

impl Default for Settings {
    fn default() -> Self {
        Settings {
            vendor: PROVIDERS[0].vendor.into(),
            model: String::new(),
            mode: Mode::DryRun.as_str().into(),
            app: String::new(),
            set_up: false,
            voice: VOICES[0].stt.into(),
            brain: String::new(),
            replies: "both".into(),
            cursor: true,
            claude_model: String::new(),
        }
    }
}

impl Settings {
    /// `~/.windive/windows-app.json`, next to the consent file.
    /// Push to talk's speech-to-text choice.
    pub fn voice(&self) -> &'static Voice {
        voice(&self.voice)
    }

    pub fn path() -> Option<PathBuf> {
        let consent = windive_client_core::consent::default_path()?;
        Some(consent.with_file_name(FILE))
    }

    /// The saved settings; the defaults when there are none or they cannot
    /// be read.
    pub fn load() -> Settings {
        Self::path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    /// Settings from the file's text. Windows tools (Windows PowerShell 5's
    /// `Set-Content -Encoding utf8`, older Notepad) start UTF-8 files with a
    /// byte-order mark, which JSON does not allow: skip it.
    pub fn parse(text: &str) -> Option<Settings> {
        serde_json::from_str(text.strip_prefix('\u{feff}').unwrap_or(text)).ok()
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::path().ok_or("no home folder to keep the settings in")?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        }
        let text = serde_json::to_string_pretty(self).expect("settings serialize");
        std::fs::write(&path, text).map_err(|e| format!("cannot save {}: {e}", path.display()))
    }

    pub fn provider(&self) -> &'static Provider {
        provider(&self.vendor)
    }

    /// The brain's `vendor:model`.
    pub fn spec(&self) -> String {
        let p = self.provider();
        let model = self.model.trim();
        let model = if model.is_empty() { p.default_model } else { model };
        format!("{}:{model}", p.vendor)
    }

    pub fn mode(&self) -> Mode {
        Mode::parse(&self.mode)
            .filter(|m| MODES.iter().any(|(o, _)| o == m))
            .unwrap_or(Mode::DryRun)
    }
}

pub const FILE: &str = "windows-app.json";

/// Hosted planners that take two images a step without slowing down; a
/// model on this PC gets one.
const HOSTED_VISION: [&str; 4] = ["openai", "anthropic", "gemini", "openrouter"];

/// The environment the app gives the brain it starts: the model, and the key
/// when the provider takes one. The key goes only to that process.
pub fn brain_env(settings: &Settings, key: &dyn Fn(&str) -> Option<String>) -> Vec<(String, String)> {
    let voice = settings.voice();
    let mut env = vec![
        ("WINDIVE_PROVIDER".to_string(), settings.spec()),
        // Always named, so the brain never picks a hosted speech service by
        // itself because some key happens to be set.
        ("WINDIVE_STT".to_string(), voice.stt.to_string()),
    ];
    let mut names = vec![settings.provider().key_env, voice.key_env];
    if settings.live() {
        // The live model hears the microphone itself: no speech service.
        // Its checker runs on the same key.
        env.retain(|(k, _)| k != "WINDIVE_STT");
        env.push(("WINDIVE_STT".into(), "off".into()));
        env.push(("WINDIVE_DECIDER".into(), LIVE_DECIDER.into()));
        names.push(Some("GEMINI_API_KEY"));
    }
    if settings.vendor == "gemini" && !settings.live() {
        // The checker that watches the screen while steps run (an
        // unexpected dialog, a page that moved) needs a model of its own;
        // the planner's Gemini key runs it.
        env.push(("WINDIVE_DECIDER".into(), LIVE_DECIDER.into()));
    }
    if HOSTED_VISION.contains(&settings.vendor.as_str()) {
        // The newest two frames each step: the planner sees what is moving
        // (a page still loading, a menu opening), not one still.
        env.push(("WINDIVE_FRAMES_PER_TURN".into(), "2".into()));
    }
    names.sort();
    names.dedup();
    for name in names.into_iter().flatten() {
        if let Some(k) = key(name).filter(|k| !k.trim().is_empty()) {
            env.push((name.to_string(), k.trim().to_string()));
        }
    }
    env
}

/// Where an on-device speech model stands, from `speech-model status`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpeechModel {
    Ready,
    /// Not downloaded yet: Settings offers the download.
    Missing,
    /// This brain cannot run on-device speech (its Python or the local-stt
    /// packages): a download would not help. The sentence says what would.
    CannotRun(String),
}

/// Read `windive speech-model status`'s lines for `spec` (and its stderr,
/// which says why on an unsupported Python).
pub fn speech_model_status(stdout: &str, stderr: &str, spec: &str) -> SpeechModel {
    let lines: Vec<&str> = stdout.lines().map(str::trim).collect();
    if lines.contains(&"unavailable") {
        let why = stderr.trim();
        return SpeechModel::CannotRun(if why.is_empty() {
            "On-device speech needs Python 3.12 or 3.13 in WinDive's brain.".into()
        } else {
            why.to_string()
        });
    }
    if lines.contains(&"needs-runtime") {
        return SpeechModel::CannotRun(
            "On-device speech is not part of this brain yet (its local-stt packages are not installed). \
             In a source checkout, run in the WinDive folder: .venv\\Scripts\\python -m pip install -e \".[local-stt]\""
                .into(),
        );
    }
    if lines.contains(&format!("{spec} ready").as_str()) {
        SpeechModel::Ready
    } else {
        SpeechModel::Missing
    }
}

/// One line of `speech-model install`: progress (0 to 1), done, or why it failed.
#[derive(Debug, Clone, PartialEq)]
pub enum Install {
    Progress(f64),
    Ready,
    Failed(String),
}

pub fn install_line(line: &str) -> Option<Install> {
    let line = line.trim();
    if let Some(p) = line.strip_prefix("progress ") {
        return p.parse().ok().map(|p: f64| Install::Progress(p.clamp(0.0, 1.0)));
    }
    if line == "ready" {
        return Some(Install::Ready);
    }
    line.strip_prefix("error ").map(|why| Install::Failed(why.to_string()))
}

/// Why push to talk cannot start with these settings, or None.
pub fn talk_not_ready(settings: &Settings, has_voice_key: bool) -> Option<String> {
    let v = settings.voice();
    if v.stt == "off" {
        return Some(format!(
            "Voice is off. Pick a speech model in Settings > Voice to talk with {TALK_KEYS}."
        ));
    }
    if v.key_env.is_some() && !has_voice_key {
        return Some("The OpenAI speech service needs an OpenAI key: add it in Settings > Voice.".into());
    }
    None
}

/// Why a request cannot start with these settings, in words for the user;
/// None when it can.
pub fn not_ready(settings: &Settings, has_key: bool, mode: Mode, app: &str) -> Option<String> {
    let p = settings.provider();
    if p.key_env.is_some() && !has_key {
        return Some(format!(
            "{} needs an API key. Open Settings, paste the key and save.",
            p.label
        ));
    }
    if mode == Mode::Background && (app.is_empty() || app == WHOLE_SCREEN) {
        return Some("Background mode acts inside one app: pick the app first.".into());
    }
    if p.vendor == "fake" && mode != Mode::DryRun {
        return Some("The demo model only plans dry runs. Pick Dry run, or choose a real model in Settings.".into());
    }
    None
}

/// [`not_ready`] for hands-free with Claude Code or Gemini Live as the
/// brain: they do the planning, so the model in Settings (the demo model,
/// or one without its key) does not matter. Live needs its Gemini key.
pub fn own_brain_not_ready(settings: &Settings, has_gemini_key: bool, mode: Mode, app: &str) -> Option<String> {
    if mode == Mode::Background && (app.is_empty() || app == WHOLE_SCREEN) {
        return Some("Background mode acts inside one app: pick the app first.".into());
    }
    if settings.live() && !has_gemini_key {
        return Some(NO_GEMINI_KEY.into());
    }
    None
}

/// The apps the picker offers: the executable names (no folder, no `.exe`)
/// of apps with a window on screen, Store apps by their own executable,
/// without the shell, tool windows, this app itself and the names Private
/// mode refuses (Windows Terminal, the Store frame host). Sorted, each once.
pub fn pickable_apps(raws: &[RawWindow], image: &dyn Fn(u32) -> Option<String>, own_pid: u32) -> Vec<String> {
    let mut names: Vec<String> = raws
        .iter()
        .filter(|w| w.on_screen() && !w.tool && !winlist::is_shell_window(&w.class))
        .filter_map(|w| {
            let (pid, _) = winlist::owner(w);
            if pid == own_pid {
                return None;
            }
            let path = image(pid)?;
            let file = path.rsplit(['\\', '/']).next().unwrap_or(&path);
            let stem = file
                .strip_suffix(".exe")
                .or_else(|| file.strip_suffix(".EXE"))
                .unwrap_or(file);
            let refused = winlist::exe_matches(stem, "WindowsTerminal") || winlist::is_frame_host_image(file);
            (!stem.is_empty() && !refused).then(|| stem.to_string())
        })
        .collect();
    names.sort_by_key(|n| n.to_ascii_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    names
}

/// A run's output line as the app shows it, or None for lines that only
/// matter in a terminal or a bug report (session ids, the verification note).
pub fn pretty_line(line: &str) -> Option<String> {
    if line.starts_with("session ") || line.starts_with("brain verified") {
        return None;
    }
    // A refusal that ends the request is shown once, as its end ("✗ ..."):
    // its copy in the session log would say the same twice.
    if let Some(rest) = line.strip_prefix("log: brain error ")
        && ["audio:", "audio_empty:", "audio_busy:", "missing_key:", "dry_run_only:"]
            .iter()
            .any(|code| rest.starts_with(code))
    {
        return None;
    }
    // Confirmations: the question was shown live ("Waiting for you: ...").
    if line.starts_with("log: asking you: ") {
        return None;
    }
    if let Some(why) = line.strip_prefix("log: confirm true: ") {
        return Some(format!("✓ Allowed ({why})"));
    }
    if let Some(why) = line.strip_prefix("log: confirm false: ") {
        return Some(format!("✗ Not allowed ({why})"));
    }
    // The tray's Stop button stops the same way Esc twice does.
    if line == "stopped: Esc pressed twice" {
        return Some("Stopped.".into());
    }
    if let Some(text) = line.strip_prefix("say: ") {
        return Some(format!("WinDive: {text}"));
    }
    // Push to talk: what the brain heard is the request.
    if let Some(text) = line.strip_prefix(windive_client_core::runner::HEARD_PREFIX) {
        return Some(format!("You said: “{text}”"));
    }
    // "c_000000000003 ok=true click 640 360 (dry run, would post: ...)"
    if let Some((id, rest)) = line.split_once(' ')
        && id.starts_with("c_")
    {
        if let Some(rest) = rest.strip_prefix("ok=true") {
            let rest = rest.trim_start();
            // A `say` command repeats what the "say:" line shows.
            if rest.starts_with("say ") || rest.is_empty() {
                return None;
            }
            return Some(format!("✓ {rest}"));
        }
        if let Some(rest) = rest.strip_prefix("ok=false") {
            return Some(format!("✗ {}", rest.trim_start().trim_start_matches(": ")));
        }
    }
    Some(line.to_string())
}

/// A finished request's closing words: `c_… ok=true done "Settings is open."`.
fn done_text(line: &str) -> Option<String> {
    let (id, rest) = line.split_once(' ')?;
    let rest = rest.strip_prefix("ok=true")?.trim_start().strip_prefix("done ")?;
    let text = rest.trim().trim_matches('"').trim();
    (id.starts_with("c_") && !text.is_empty()).then(|| text.to_string())
}

/// What the caption on the screen says for a runner line: what WinDive
/// says or ends with, what it heard (so a mishearing shows at once), and a
/// spoken answer.
pub fn caption_text(line: &str) -> Option<String> {
    if let Some(text) = line.strip_prefix("say: ") {
        return Some(text.to_string());
    }
    if let Some(text) = done_text(line) {
        return Some(text);
    }
    if let Some(text) = line.strip_prefix(windive_client_core::runner::HEARD_PREFIX) {
        return Some(format!("You: “{text}”"));
    }
    if let Some(a) = line.strip_prefix(windive_client_core::runner::ANSWERED_PREFIX) {
        return Some(format!("You said {a}."));
    }
    if line
        .strip_prefix("log: brain error audio_not_addressed: ")
        .is_some_and(|m| m.starts_with("Yes?"))
    {
        return Some("Yes? I'm listening.".into());
    }
    None
}

/// A runner line while hands-free listening is on, for the tray's log. The
/// open microphone hears coughs and the room: "No speech heard" is not news,
/// and speech that was not for WinDive shows quietly. Other speech errors
/// (no speech model yet) are shown, as no request ends on them.
pub fn hands_free_line(line: &str) -> Option<String> {
    if let Some(msg) = line.strip_prefix("log: brain error audio: ") {
        return (msg != "No speech heard").then(|| format!("⚠ {msg}"));
    }
    if let Some(msg) = line.strip_prefix("log: brain error audio_not_addressed: ") {
        return Some(format!("· {msg}"));
    }
    if line.starts_with("log: brain error audio_busy:")
        || line.starts_with(windive_client_core::runner::ANSWERED_PREFIX)
    {
        return None;
    }
    pretty_line(line)
}

/// What hands-free says aloud for a runner line: what the brain says, a
/// short "Okay" once it heard a request, and "Yes?" when it was called by
/// name with nothing after it. Everything else stays in the log.
pub fn spoken_reply(line: &str) -> Option<String> {
    if let Some(text) = line.strip_prefix("say: ") {
        return Some(text.to_string());
    }
    if let Some(text) = done_text(line) {
        return Some(text);
    }
    if line.starts_with(windive_client_core::runner::HEARD_PREFIX) {
        return Some("Okay.".into());
    }
    if let Some(a) = line.strip_prefix(windive_client_core::runner::ANSWERED_PREFIX) {
        return Some(
            if a == "yes" {
                "Okay, doing it."
            } else {
                "Okay, I won't."
            }
            .into(),
        );
    }
    if line
        .strip_prefix("log: brain error audio_not_addressed: ")
        .is_some_and(|m| m.starts_with("Yes?"))
    {
        return Some("Yes?".into());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hands_free_keeps_room_noise_out_of_the_log_and_speaks_only_short_replies() {
        assert_eq!(hands_free_line("log: brain error audio: No speech heard"), None);
        assert_eq!(
            hands_free_line("log: brain error audio: Pick a speech model in Settings > Voice.").as_deref(),
            Some("⚠ Pick a speech model in Settings > Voice.")
        );
        assert_eq!(
            hands_free_line("log: brain error audio_not_addressed: Not for WinDive: “pass the salt”").as_deref(),
            Some("· Not for WinDive: “pass the salt”")
        );
        assert_eq!(
            hands_free_line("log: brain error audio_busy: Still transcribing, try again"),
            None
        );
        assert_eq!(
            hands_free_line("heard: open the settings").as_deref(),
            Some("You said: “open the settings”")
        );
        assert_eq!(
            spoken_reply("say: The file is saved.").as_deref(),
            Some("The file is saved.")
        );
        assert_eq!(spoken_reply("heard: open the settings").as_deref(), Some("Okay."));
        assert_eq!(
            spoken_reply("log: brain error audio_not_addressed: Yes? Say what to do after WinDive").as_deref(),
            Some("Yes?")
        );
        assert_eq!(
            spoken_reply("log: brain error audio_not_addressed: Not for WinDive: “hi”"),
            None
        );
        assert_eq!(spoken_reply("c_000000000001 ok=true click 10 10"), None);
    }

    fn win(hwnd: isize, pid: u32, class: &str) -> RawWindow {
        RawWindow {
            hwnd,
            pid,
            visible: true,
            cloaked: false,
            iconic: false,
            tool: false,
            bounds: [0, 0, 100, 100],
            class: class.into(),
            frame_host: false,
            hosted: Vec::new(),
        }
    }

    #[test]
    fn the_picker_lists_each_app_once_without_the_shell_tools_or_refused_hosts() {
        let mut tool = win(5, 50, "Tooltip");
        tool.tool = true;
        let mut hidden = win(6, 60, "Hidden");
        hidden.iconic = true;
        let raws = [
            win(1, 10, "Notepad"),
            win(2, 11, "Notepad"),
            win(3, 20, "Shell_TrayWnd"),
            win(4, 30, "CASCADIA_HOSTING_WINDOW_CLASS"),
            tool,
            hidden,
            win(7, 99, "WinDiveTray"),
            win(8, 40, "Chrome_WidgetWin_1"),
        ];
        let image = |pid: u32| {
            Some(
                match pid {
                    10 | 11 => r"C:\Windows\notepad.exe",
                    20 => r"C:\Windows\explorer.exe",
                    30 => r"C:\Program Files\WindowsApps\WindowsTerminal.exe",
                    40 => r"C:\Program Files\Google\Chrome\chrome.exe",
                    50 => r"C:\x\tooltip.exe",
                    60 => r"C:\x\minimized.exe",
                    99 => r"C:\ft\windive-tray.exe",
                    _ => return None,
                }
                .to_string(),
            )
        };
        assert_eq!(pickable_apps(&raws, &image, 99), ["chrome", "notepad"]);
    }

    #[test]
    fn settings_name_the_model_and_hand_only_its_key_to_the_brain() {
        let mut s = Settings::default();
        assert_eq!(s.spec(), "fake:demo");
        let keys = |k: &str| (k == "OPENAI_API_KEY").then(|| " sk-x ".to_string());
        assert_eq!(
            brain_env(&s, &keys),
            [
                ("WINDIVE_PROVIDER".into(), "fake:demo".into()),
                ("WINDIVE_STT".into(), "off".into())
            ]
        );
        s.vendor = "openai".into();
        assert_eq!(s.spec(), "openai:gpt-6-luna");
        s.model = " gpt-custom ".into();
        assert_eq!(s.spec(), "openai:gpt-custom");
        assert_eq!(
            brain_env(&s, &keys),
            [
                ("WINDIVE_PROVIDER".into(), "openai:gpt-custom".into()),
                ("WINDIVE_STT".into(), "off".into()),
                ("WINDIVE_FRAMES_PER_TURN".into(), "2".into()),
                ("OPENAI_API_KEY".into(), "sk-x".into())
            ]
        );
        // OpenAI for both: its key is handed over once.
        s.voice = "openai:gpt-4o-mini-transcribe".into();
        assert_eq!(
            brain_env(&s, &keys)
                .iter()
                .filter(|(k, _)| k == "OPENAI_API_KEY")
                .count(),
            1
        );
        assert_eq!(brain_env(&s, &|_| Some("  ".into())).len(), 3, "a blank key is no key");
        // A local planner with OpenAI speech: only the speech key.
        s.vendor = "lmstudio".into();
        assert_eq!(
            brain_env(&s, &keys)[1..],
            [
                ("WINDIVE_STT".into(), "openai:gpt-4o-mini-transcribe".into()),
                ("OPENAI_API_KEY".into(), "sk-x".into())
            ]
        );
        s.voice = "whisper:small".into();
        assert!(
            !brain_env(&s, &keys).iter().any(|(k, _)| k == "OPENAI_API_KEY"),
            "no key it does not use"
        );
        // Gemini Live: no speech service, a Gemini checker, the Gemini key.
        s.brain = GEMINI_LIVE.into();
        let gemini = |k: &str| (k == "GEMINI_API_KEY").then(|| "g-key".to_string());
        let env = brain_env(&s, &gemini);
        assert!(env.contains(&("WINDIVE_STT".into(), "off".into())), "{env:?}");
        assert!(
            env.contains(&("WINDIVE_DECIDER".into(), LIVE_DECIDER.into())),
            "{env:?}"
        );
        assert!(env.contains(&("GEMINI_API_KEY".into(), "g-key".into())), "{env:?}");
        assert_eq!(env.iter().filter(|(k, _)| k == "WINDIVE_STT").count(), 1);
        // A local planner: one frame a step, and no hosted checker.
        s.brain = String::new();
        let env = brain_env(&s, &gemini);
        assert!(
            !env.iter().any(|(k, _)| k == "WINDIVE_DECIDER" || k == "GEMINI_API_KEY"),
            "{env:?}"
        );
        assert!(!env.iter().any(|(k, _)| k == "WINDIVE_FRAMES_PER_TURN"));
        // A Gemini planner: its key also runs the checker that watches steps.
        s.vendor = "gemini".into();
        let env = brain_env(&s, &gemini);
        assert!(
            env.contains(&("WINDIVE_DECIDER".into(), LIVE_DECIDER.into())),
            "{env:?}"
        );
        assert!(env.contains(&("WINDIVE_FRAMES_PER_TURN".into(), "2".into())));
        s.vendor = "no-such".into();
        assert_eq!(s.provider().vendor, "fake", "an unknown vendor falls back to the demo");
    }

    #[test]
    fn captions_show_what_windive_says_and_hears_and_replies_follow_the_setting() {
        assert_eq!(
            caption_text("say: May I press return? Say yes or no.").as_deref(),
            Some("May I press return? Say yes or no.")
        );
        let done = r#"c_000000000007 ok=true done "Settings is open.""#;
        assert_eq!(caption_text(done).as_deref(), Some("Settings is open."));
        assert_eq!(spoken_reply(done).as_deref(), Some("Settings is open."));
        assert_eq!(
            caption_text("heard: open chrome").as_deref(),
            Some("You: “open chrome”")
        );
        assert_eq!(caption_text("answered: yes").as_deref(), Some("You said yes."));
        assert_eq!(caption_text("c_000000000008 ok=true click 10 20"), None);
        assert_eq!(
            caption_text("log: brain error audio_not_addressed: Not for WinDive: \"hi\""),
            None
        );
        let mut s = Settings::default();
        assert!(s.speaks() && s.shows(), "both by default");
        s.replies = "show".into();
        assert!(!s.speaks() && s.shows());
        s.replies = "off".into();
        assert!(!s.speaks() && !s.shows());
        assert!(Settings::default().cursor);
    }

    #[test]
    fn settings_round_trip_and_never_hold_a_key() {
        let s = Settings {
            vendor: "anthropic".into(),
            model: String::new(),
            mode: "background".into(),
            app: "notepad".into(),
            set_up: true,
            voice: "whisper:small".into(),
            brain: CLAUDE_CODE.into(),
            replies: "show".into(),
            cursor: false,
            claude_model: "sonnet".into(),
        };
        let text = serde_json::to_string(&s).unwrap();
        assert!(!text.to_ascii_lowercase().contains("key"));
        assert_eq!(serde_json::from_str::<Settings>(&text).unwrap(), s);
        assert_eq!(s.mode(), Mode::Background);
        // An older or hand-edited file: missing fields take the defaults.
        let partial = Settings::parse(r#"{"vendor":"gemini"}"#).unwrap();
        // A file saved with a byte-order mark still reads.
        assert_eq!(Settings::parse(&format!("\u{feff}{text}")).unwrap(), s);
        assert_eq!(partial.spec(), "gemini:gemini-3.1-flash-lite");
        assert!(!partial.set_up);
        let unknown = Settings {
            mode: "turbo".into(),
            ..Settings::default()
        };
        assert_eq!(
            unknown.mode(),
            Mode::DryRun,
            "a mode the tray does not offer is a dry run"
        );
    }

    #[test]
    fn speech_model_lines_read_as_what_settings_shows() {
        let spec = "whisper:small";
        let both = "parakeet:v3 missing\nwhisper:small ready\n";
        assert_eq!(speech_model_status(both, "", spec), SpeechModel::Ready);
        assert_eq!(
            speech_model_status("whisper:small missing\n", "", spec),
            SpeechModel::Missing
        );
        let SpeechModel::CannotRun(why) = speech_model_status("needs-runtime\nwhisper:small missing\n", "", spec)
        else {
            panic!("no runtime: a download would not help");
        };
        assert!(why.contains("local-stt"), "{why}");
        let SpeechModel::CannotRun(why) = speech_model_status("unavailable\n", "Python 3.11 here\n", spec) else {
            panic!("wrong Python");
        };
        assert_eq!(why, "Python 3.11 here");
        assert_eq!(install_line("progress 0.42"), Some(Install::Progress(0.42)));
        assert_eq!(install_line("ready"), Some(Install::Ready));
        assert_eq!(
            install_line("error disk full"),
            Some(Install::Failed("disk full".into()))
        );
        assert_eq!(install_line("Downloading..."), None);
    }

    #[test]
    fn drive_is_offered_and_its_question_says_how_to_take_over_and_stop() {
        assert!(MODES.iter().any(|(m, _)| *m == Mode::Drive));
        let s = Settings {
            mode: "drive".into(),
            ..Settings::default()
        };
        assert_eq!(s.mode(), Mode::Drive, "a saved Drive choice is kept");
        let q = drive_question(Some("CalculatorApp"));
        assert!(
            q.contains("in CalculatorApp (clicks and keys anywhere else are refused)"),
            "{q}"
        );
        assert!(q.contains("takes over") && q.contains("Esc twice"), "{q}");
        assert!(drive_question(None).contains("anywhere on your screen"));
        // The demo model never drives.
        let demo = Settings {
            vendor: "fake".into(),
            ..Settings::default()
        };
        assert!(not_ready(&demo, true, Mode::Drive, WHOLE_SCREEN).is_some());
    }

    #[test]
    fn push_to_talk_is_off_until_a_speech_model_is_picked() {
        let mut s = Settings::default();
        assert_eq!(s.voice, "off");
        assert!(talk_not_ready(&s, false).unwrap().contains("Voice is off"));
        s.voice = "whisper:small".into();
        assert_eq!(talk_not_ready(&s, false), None);
        s.voice = "openai:gpt-4o-mini-transcribe".into();
        assert!(talk_not_ready(&s, false).unwrap().contains("OpenAI key"));
        assert_eq!(talk_not_ready(&s, true), None);
        s.voice = "something-old".into();
        assert_eq!(s.voice().stt, "off", "an unknown choice is off, never a hosted service");
        // An older settings file without a voice: off.
        assert_eq!(Settings::parse(r#"{"vendor":"lmstudio"}"#).unwrap().voice().stt, "off");
    }

    #[test]
    fn a_request_says_what_is_missing_before_it_starts() {
        let demo = Settings::default();
        assert_eq!(not_ready(&demo, false, Mode::DryRun, WHOLE_SCREEN), None);
        assert!(
            not_ready(&demo, false, Mode::Guide, WHOLE_SCREEN)
                .unwrap()
                .contains("demo model")
        );
        let openai = Settings {
            vendor: "openai".into(),
            ..Settings::default()
        };
        assert!(not_ready(&openai, false, Mode::DryRun, "").unwrap().contains("API key"));
        assert!(
            not_ready(&openai, true, Mode::Background, WHOLE_SCREEN)
                .unwrap()
                .contains("pick the app")
        );
        assert_eq!(not_ready(&openai, true, Mode::Background, "notepad"), None);
        // Claude Code or Gemini Live plans: the demo model or a missing
        // planner key is no reason to refuse.
        let mut claude = Settings {
            vendor: "fake".into(),
            brain: CLAUDE_CODE.into(),
            ..Settings::default()
        };
        assert_eq!(own_brain_not_ready(&claude, false, Mode::Drive, WHOLE_SCREEN), None);
        assert!(own_brain_not_ready(&claude, false, Mode::Background, WHOLE_SCREEN).is_some());
        claude.brain = GEMINI_LIVE.into();
        assert_eq!(
            own_brain_not_ready(&claude, false, Mode::Drive, WHOLE_SCREEN),
            Some(NO_GEMINI_KEY.into())
        );
        assert_eq!(own_brain_not_ready(&claude, true, Mode::Drive, WHOLE_SCREEN), None);
    }

    #[test]
    fn output_lines_read_as_steps() {
        assert_eq!(pretty_line("session s_123 with windive/0.2"), None);
        assert_eq!(
            pretty_line("c_000000000002 ok=true click 640 360 (dry run, would post: mouse_move 1 2)").as_deref(),
            Some("✓ click 640 360 (dry run, would post: mouse_move 1 2)")
        );
        assert_eq!(
            pretty_line("c_000000000004 ok=false press enter: off_target_window").as_deref(),
            Some("✗ press enter: off_target_window")
        );
        assert_eq!(pretty_line("c_000000000001 ok=true say \"hi\""), None);
        assert_eq!(pretty_line("say: hi").as_deref(), Some("WinDive: hi"));
        assert_eq!(pretty_line("stopped: Esc pressed twice").as_deref(), Some("Stopped."));
        assert_eq!(pretty_line("log: asking you: press return"), None);
        assert_eq!(
            pretty_line("log: confirm true: you allowed it").as_deref(),
            Some("✓ Allowed (you allowed it)")
        );
        assert_eq!(
            pretty_line("log: confirm false: no answer in time").as_deref(),
            Some("✗ Not allowed (no answer in time)")
        );
        assert_eq!(pretty_line("log: brain error audio: No speech heard"), None);
        assert_eq!(
            pretty_line("log: brain error rate_limited: slow down").as_deref(),
            Some("log: brain error rate_limited: slow down"),
            "errors that do not end the request stay"
        );
        assert_eq!(
            pretty_line("heard: open the settings").as_deref(),
            Some("You said: “open the settings”")
        );
        assert_eq!(
            pretty_line("log: brain error x: y").as_deref(),
            Some("log: brain error x: y")
        );
    }
}
