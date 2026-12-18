//! The command line both client binaries share.
//!
//! ```text
//! windive-windows --fake [--brain ws://127.0.0.1:8765/v1/session] [--text "..."]
//!                  [--mode dry-run|background|drive] [--private NAME] [--seconds N]
//! ```
//!
//! Dry-run is the default. `--fake` uses the fake backends (fixture frame,
//! scripted accessibility tree, input recorder): nothing on this machine is
//! captured or touched. Without `--fake` the OS backends are used once they
//! exist. A headless client denies every confirmation.

use std::time::{Duration, Instant};

use crate::backend::Backends;
use crate::consent;
use crate::disclosure;
use crate::fakes;
use crate::owner;
use crate::privacy::{CaptureScope, TargetBinding, private_display};
use crate::protocol::{BrainEvent, CommandResult, DEFAULT_BRAIN_URL, Mode};
use crate::session::{ANOTHER_WINDIVE, Client, ClientConfig, UserMonitor};
use crate::transport::{Transport, WsTransport};

#[derive(Debug, Clone, PartialEq)]
pub struct Args {
    pub brain: String,
    pub text: Option<String>,
    pub mode: Mode,
    pub private: Option<String>,
    pub fake: bool,
    pub seconds: u64,
    /// Accept the recipients the run names without being asked (real runs
    /// ask in the terminal before the first frame).
    pub yes: bool,
}

pub fn parse_args(args: &[String]) -> Result<Args, String> {
    let mut a = Args {
        brain: DEFAULT_BRAIN_URL.into(),
        text: None,
        mode: Mode::DryRun,
        private: None,
        fake: false,
        seconds: 30,
        yes: false,
    };
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let mut value = || it.next().cloned().ok_or(format!("{flag} needs a value"));
        match flag.as_str() {
            "--brain" => a.brain = value()?,
            "--text" => a.text = Some(value()?),
            "--mode" => a.mode = Mode::parse(&value()?).ok_or("mode is dry-run, background, guide or drive")?,
            "--private" => a.private = Some(value()?),
            "--seconds" => a.seconds = value()?.parse().map_err(|_| "seconds must be a number")?,
            "--fake" => a.fake = true,
            "--yes" => a.yes = true,
            "--help" | "-h" => return Err(USAGE.into()),
            other => return Err(format!("unknown argument {other}\n{USAGE}")),
        }
    }
    // TODO(drive): drive stays refused until (1) a consent flow exists and
    // (2) the drive fixes from the #55 review have run on a real Windows
    // desktop: held keys left out of the modifier guard and released on Esc
    // twice, takeover, a cut-short SendInput and exit (plan::Held,
    // Input::release_all, Client's Drop); takeover firing while a batch runs
    // (Client::poll_user before every command); drive points and keys
    // refused outside the target in Private mode (keys::require_on_target).
    // All are built and tested with fakes; none has run on Windows yet.
    if a.mode == Mode::Drive {
        return Err("drive mode needs the app's consent flow, which this headless client does not have".into());
    }
    // Background acts only on a bound app, and only --private binds one: a full
    // screen session would answer every acting line with no_target_app (#1155).
    if a.mode == Mode::Background && a.private.is_none() {
        return Err("background mode acts on one app: add --private APP, for example --private notepad".into());
    }
    if a.text.as_ref().is_some_and(|text| text.trim().is_empty()) {
        return Err("--text needs a non-empty request".into());
    }
    Ok(a)
}

pub const USAGE: &str = "usage: --fake [--brain URL] [--text TEXT] [--mode dry-run|background|guide] [--private NAME] [--seconds N] [--yes]";

/// The fake app instance `--private` binds to in fake runs.
pub const FAKE_TARGET: TargetBinding = TargetBinding {
    pid: 4242,
    start_time: 1,
};
const TASK_TIMEOUT: &str = "timed out before the task ended";
/// Brain errors that refuse the request itself: the model has no key, or a
/// scripted demo model was asked to act outside dry-run.
const REFUSED_REQUEST: [&str; 2] = ["missing_key", "dry_run_only"];
/// Push to talk the brain could not turn into a task: nothing heard, could
/// not transcribe, still busy with the last one. No task will start.
const REFUSED_SPEECH: [&str; 5] = ["missing_key", "dry_run_only", "audio", "audio_empty", "audio_busy"];
/// The brain transcribes at most this much of one push to talk
/// (server/session.py MAX_TALK_S); the client ends the recording there.
pub const MAX_TALK: Duration = Duration::from_secs(120);

/// One poll of the microphone while the talk keys are held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heard {
    /// More of the recording: PCM16 24 kHz mono, little endian.
    Audio(Vec<u8>),
    /// Nothing new yet; still recording.
    Nothing,
    /// The talk keys were released: the recording is complete.
    Ended,
}

/// Push to talk's recording, polled with how long it may wait for more.
/// It must return within that time.
pub type Speech = Box<dyn FnMut(Duration) -> Result<Heard, String>>;
/// What a run without `--text` prints: it captured nothing.
pub const NO_SCREEN_SENT: &str = "connected, no screen sent (no --text: connection check only)";
/// Printed for a brain this launch did not start: it holds no token we
/// gave it, so it cannot prove what it is.
pub const NOT_VERIFIED: &str = "brain not verified: this launch did not start the brain";

/// The binaries' exit code for a run: 0 when the task finished (or there was
/// no task, only a connection check), 3 when another WinDive's brain refused
/// the run, 1 with the reason on stderr otherwise.
/// Lines already went to stdout, so a failed task still shows its results.
pub fn exit_code(result: Result<(), String>) -> i32 {
    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("error: {e}");
            if e.starts_with(ANOTHER_WINDIVE) {
                ANOTHER_WINDIVE_EXIT
            } else {
                1
            }
        }
    }
}

/// The exit code when another WinDive's brain refused this run: the Start
/// menu entry tells the user to close that WinDive instead of starting a
/// second brain that cannot get the port.
pub const ANOTHER_WINDIVE_EXIT: i32 = 3;

pub fn main(client_name: &str, real: fn() -> Result<Backends, String>) -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a = match parse_args(&args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    let backends = if a.fake {
        fakes::backends(a.private.as_ref().map(|_| FAKE_TARGET)).0
    } else {
        match real() {
            Ok(b) => b,
            Err(e) => {
                eprintln!("{e}");
                return 2;
            }
        }
    };
    let mut hooks = RunHooks::fake();
    if !a.fake {
        hooks.consent = Some(consent::Gate::terminal(a.yes));
    }
    exit_code(run_with_output(client_name, &a, backends, hooks, |line| {
        println!("{line}")
    }))
}

/// What an OS binary adds to [`run`]: the real Private-mode target and the
/// user-input monitor (low-level hooks on Windows).
pub struct RunHooks {
    /// The app instance `--private NAME` binds to.
    pub target: TargetBinding,
    /// User input from the OS monitor. The session owns it and polls it
    /// between brain messages and before every command (Esc twice stops
    /// everything, other input takes over).
    pub user_events: UserMonitor,
    /// The consent step before the first frame. None only for `--fake`
    /// runs, which send the fixture frame, never this computer's screen.
    pub consent: Option<consent::Gate>,
    /// The owner token of the brain this run started itself (Windows starts
    /// the bundled brain). None: the token a launcher put in the environment
    /// for this brain URL, if any (`owner::from_env`).
    pub owner_token: Option<String>,
    /// Push to talk: the request is this recording instead of `--text`.
    pub speech: Option<Speech>,
    /// Hold the session open for an agent driving it through the brain's MCP
    /// server (Claude Code, Codex, Cursor): no request of its own, frames
    /// and commands until this returns false, Esc twice or Stop.
    pub agent: Option<Agent>,
    /// Asks the person about steps the safety gate holds (the tray's
    /// confirmation pill). None: they are denied, as before.
    pub ask: Option<crate::session::ConfirmAsker>,
    /// The person allowed Drive mode (their real mouse and keyboard) for
    /// this run. Without it a Drive session refuses every acting line.
    pub drive_consent: bool,
    /// A companion overlay: told where each acting line lands.
    pub show: Option<crate::session::ActShower>,
    /// A drawing overlay: paints draw lines (the `draw` capability), and
    /// the flag it sets when the person clears them.
    pub ink: Option<(crate::session::InkShower, std::sync::Arc<std::sync::atomic::AtomicBool>)>,
    /// Hands-free: an open microphone, read until `agent` says stop, Esc
    /// twice or Stop. Each utterance it hears goes to the brain, which acts
    /// on it (saying "WinDive" first is optional). No request of its own.
    pub listen: Option<Listen>,
}

/// Hands-free listening.
pub struct Listen {
    /// The open microphone.
    pub mic: Speech,
    /// The person's own agent (Claude Code) takes each request: the brain
    /// hands back what it heard (`input.heard`) instead of planning a task,
    /// and the agent acts through the brain's MCP tools on this session.
    /// Called with the request and whether it was "stop". None: the
    /// brain's planner does the work.
    pub hand_off: Option<HandOff>,
    /// Live mode: the microphone and the screen stream straight to the
    /// brain's live model (Gemini Live), which watches the screen as video,
    /// hears every word as it is said and acts while the person talks.
    pub live: bool,
}

/// Takes a heard request: its words, and whether it was "stop".
pub type HandOff = Box<dyn FnMut(&str, bool)>;

/// While an agent may drive: called between brain messages.
pub type Agent = Box<dyn FnMut() -> bool>;

/// Shown once hands-free listening is on.
pub const HANDS_FREE_READY: &str = "Hands-free: listening. Start with \"WinDive\", then just keep talking: no need to \
     say it again while you talk with it. \"Stop\" stops a task; \"thanks\" or \"that's all\" ends the \
     conversation. Stop or Esc twice ends listening.";

/// Shown once live mode is on: `{}` is the live model.
pub fn live_ready(model: &str) -> String {
    format!(
        "Live with {model}: it watches your screen as video and hears you as you talk. Just talk to it, no wake \
         word; it acts while you speak. Stop or Esc twice ends live mode."
    )
}

/// Live mode: what the person said is shown once it stops growing this long.
const HEARD_SETTLE: Duration = Duration::from_millis(500);

/// How long the brain may take to connect its live model.
const LIVE_CONNECT: Duration = Duration::from_secs(20);

/// Shown once an agent session is ready.
pub const AGENT_READY: &str = "Ready for your agent: it can see this screen and act through WinDive's safety gate \
     until you stop. Esc twice stops everything.";

impl RunHooks {
    /// The hooks of a `--fake` run: the fake target, no user input, no
    /// consent step.
    pub fn fake() -> Self {
        RunHooks {
            target: FAKE_TARGET,
            user_events: Box::new(Vec::new),
            consent: None,
            owner_token: None,
            speech: None,
            agent: None,
            ask: None,
            drive_consent: false,
            listen: None,
            show: None,
            ink: None,
        }
    }
}

/// Connect, send one request, answer the brain until the task ends or time is up.
/// A timeout or a task the brain stopped is an error; its lines are dropped
/// (the binaries use [`run_with_output`], which prints them first).
pub fn run(client_name: &str, a: &Args, backends: Backends) -> Result<Vec<String>, String> {
    run_with(client_name, a, backends, RunHooks::fake())
}

/// [`run`] with a real target and a user-input monitor.
pub fn run_with(client_name: &str, a: &Args, backends: Backends, hooks: RunHooks) -> Result<Vec<String>, String> {
    let mut lines = Vec::new();
    run_with_output(client_name, a, backends, hooks, |line| lines.push(line))?;
    Ok(lines)
}

/// [`run_with`] that hands each line to `output` as it comes, so command
/// results and replies stay visible even when the task fails.
pub fn run_with_output(
    client_name: &str,
    a: &Args,
    backends: Backends,
    mut hooks: RunHooks,
    mut output: impl FnMut(String),
) -> Result<(), String> {
    // Don't submit a task the client would abandon at once.
    if (a.text.is_some() || hooks.speech.is_some()) && hooks.agent.is_none() && a.seconds == 0 {
        return Err(TASK_TIMEOUT.into());
    }
    let mut cfg = ClientConfig::new(client_name);
    // A brain this launch started proves its token before anything is sent
    // (Session::start fails otherwise); any other brain is named unverified.
    cfg.owner_token = hooks.owner_token.clone().or_else(|| owner::from_env(&a.brain));
    let verified = cfg.owner_token.is_some();
    cfg.mode = a.mode;
    cfg.drive_consent = a.mode == Mode::Drive && hooks.drive_consent;
    if let Some(name) = &a.private {
        // Select once. Capture still checks the bound instance on every frame.
        let display = if cfg.platform.as_deref() == Some("windows") {
            match backends.capture.displays().as_slice() {
                [] => return Err("no display".into()),
                [only] => only.id,
                displays => private_display(hooks.target, displays, &backends.capture.windows())
                    .ok_or_else(|| format!("no visible window of {name:?} on any display"))?,
            }
        } else {
            1
        };
        cfg.scope = CaptureScope::Private {
            display,
            binding: hooks.target,
            name: name.clone(),
        };
    }
    let t = WsTransport::connect(&a.brain, Duration::from_secs(5))?;
    let mut c = Client::new(cfg, t, backends);
    c.set_user_monitor(hooks.user_events);
    if let Some(ask) = hooks.ask.take() {
        c.set_confirm_asker(ask);
    }
    if let Some(show) = hooks.show.take() {
        c.set_act_shower(show);
    }
    if hooks.listen.as_ref().is_some_and(|l| l.live) {
        c.enable_live();
    }
    if let Some((ink, cleared)) = hooks.ink.take() {
        c.set_ink_shower(ink);
        c.set_cleared_flag(cleared);
    }
    let created = c.start(Duration::from_secs(5))?;
    output(format!("session {} with {}", created.session, created.brain));
    if verified {
        output("brain verified: it is the brain this launch started".into());
    } else {
        output(format!("{NOT_VERIFIED} at {}", a.brain));
    }
    output(disclosure::line(&created, &disclosure::env_base_url));
    // No request, no frame: a bare launch (the Linux menu entry, the Windows
    // Start menu check) only checks the connection and sends no frame. The
    // binaries give such a run the fake backends, so no screen backend (on
    // Wayland, the screen-share dialog) is even opened.
    let speech = hooks.speech.take();
    let agent = hooks.agent.take();
    let listen = hooks.listen.take();
    if a.text.is_none() && speech.is_none() && agent.is_none() && listen.is_none() {
        output(NO_SCREEN_SENT.into());
        return Ok(());
    }
    // Real runs: the user accepts the recipients before the first frame.
    if let Some(gate) = &mut hooks.consent {
        // A brain on another machine receives the screen itself.
        let mut recipients = disclosure::recipients(&created, &disclosure::env_base_url);
        recipients.extend(disclosure::brain_recipient(&a.brain));
        gate.check(&recipients, &mut output)?;
    }
    let sent = c.capture_once()?;
    for line in log_lines("capture", c.log.drain(..)) {
        output(line);
    }
    if !sent {
        // A refused first capture (Private-mode plan or guard) used to leave
        // no trace: the run exited 0 with nothing on screen (#793).
        output("first capture sent no frame".into());
    }
    let start = Instant::now();
    let budget = Duration::from_secs(a.seconds);
    let spoken = speech.is_some() || listen.is_some();
    let mut shown = Shown {
        spoken,
        ..Shown::default()
    };
    let outcome = match (speech, &a.text) {
        _ if listen.as_ref().is_some_and(|l| l.live) => {
            let go_on = agent.unwrap_or_else(|| Box::new(|| true));
            live(&mut c, listen.unwrap(), go_on, &mut shown, &mut output)
        }
        _ if listen.is_some() => {
            output(HANDS_FREE_READY.into());
            let go_on = agent.unwrap_or_else(|| Box::new(|| true));
            hands_free(&mut c, listen.unwrap(), go_on, &mut shown, &mut output)
        }
        _ if agent.is_some() => {
            output(AGENT_READY.into());
            hold_for_agent(&mut c, agent.unwrap(), &mut |c| shown.flush(c, &mut output))
        }
        (Some(speech), _) => match talk(&mut c, speech, &mut output) {
            Ok(true) => wait_for_task(&mut c, budget, || start.elapsed(), &REFUSED_SPEECH, &mut |c| {
                shown.flush(c, &mut output)
            }),
            Ok(false) => Ok(()), // stopped while talking: nothing was asked
            Err(e) => Err(e),
        },
        (None, Some(text)) => c.send_text(text).and_then(|()| {
            wait_for_task(&mut c, budget, || start.elapsed(), &REFUSED_REQUEST, &mut |c| {
                shown.flush(c, &mut output)
            })
        }),
        (None, None) => unreachable!("a bare launch returned above"),
    };

    // Exit: let go of anything the agent still holds (the Drop does it too,
    // for error paths; this one reports what was released).
    let released = c.release_input();
    shown.flush(&c, &mut output);
    if c.stopped() {
        output("stopped: Esc pressed twice".into());
    }
    if !released.is_empty() {
        output(format!("released: {}", released.join(", ")));
    }
    // Windows Background input refusals, one hint per command (public #900).
    for hint in c.refusal_hints() {
        output(hint);
    }
    // The rest of the session log: capture refusals, brain errors,
    // confirmations and release failures (public #907, #806).
    for line in log_lines("log", c.log.drain(..)) {
        output(line);
    }
    outcome
}

/// What the brain heard, before the task's steps: `heard: open the settings`.
pub const HEARD_PREFIX: &str = "heard: ";
/// Hands-free: the person answered a held step's question out loud.
pub const ANSWERED_PREFIX: &str = "answered: ";

/// Push to talk: stream the recording to the brain until the talk keys are
/// released, then end it. Meanwhile the session keeps answering the brain
/// (keepalive) and the screen stays fresh, so the planner sees what the user
/// sees when they let go. Returns false when Esc twice stopped it first:
/// then nothing is asked.
fn talk<T: Transport>(c: &mut Client<T>, mut speech: Speech, output: &mut impl FnMut(String)) -> Result<bool, String> {
    let start = Instant::now();
    let mut bytes = 0usize;
    loop {
        c.poll_user()?;
        if c.stopped() {
            return Ok(false);
        }
        match speech(Duration::from_millis(50))? {
            Heard::Audio(pcm) => {
                bytes += pcm.len();
                c.send_audio(&pcm)?;
            }
            Heard::Nothing => {}
            Heard::Ended => break,
        }
        if start.elapsed() >= MAX_TALK {
            output(format!(
                "push to talk: {} s is the most the brain transcribes at once; sending what you said so far",
                MAX_TALK.as_secs()
            ));
            break;
        }
        // Answer anything the brain sent meanwhile without waiting.
        c.pump(Duration::ZERO)?;
        c.capture_live()?;
    }
    c.end_audio()?;
    // 24 kHz, 2 bytes a sample.
    output(format!("sent {:.1} s of speech to the brain", bytes as f64 / 48_000.0));
    Ok(true)
}

/// How far the run's command results and replies have been shown: they go
/// out as they come (a window or terminal shows the task as it runs), each
/// once.
#[derive(Default)]
struct Shown {
    results: usize,
    said: usize,
    /// A spoken request: show what the brain heard (the task's title).
    spoken: bool,
    heard: Option<String>,
}

impl Shown {
    fn flush<T: Transport>(&mut self, c: &Client<T>, output: &mut impl FnMut(String)) {
        // Push to talk: the task's title is what the brain heard.
        if self.spoken
            && let Some(title) = &c.task_title
            && self.heard.as_ref() != Some(title)
        {
            output(format!("{HEARD_PREFIX}{title}"));
            self.heard = Some(title.clone());
        }
        for r in &c.results[self.results.min(c.results.len())..] {
            output(result_line(r, c.command_lines.get(&r.cmd_id).map(String::as_str)));
        }
        self.results = c.results.len();
        for s in &c.said[self.said.min(c.said.len())..] {
            output(format!("say: {s}"));
        }
        self.said = c.said.len();
    }
}

/// One command result for a person: its id and outcome, the command line
/// itself, what a dry run would have posted, and the error if it failed.
/// For example `c_1 ok=true click 120 80 (dry run, would post: mouse_move(...), ...)`.
pub fn result_line(r: &CommandResult, line: Option<&str>) -> String {
    let mut out = format!("{} ok={}", r.cmd_id, r.ok);
    if let Some(line) = line {
        out.push(' ');
        out.push_str(line);
    }
    if let Some(observed) = &r.observed
        && observed["via"] == "dry-run"
    {
        let planned: Vec<&str> = observed["planned"]
            .as_array()
            .map(|p| p.iter().filter_map(|e| e.as_str()).collect())
            .unwrap_or_default();
        if planned.is_empty() {
            out.push_str(" (dry run: nothing posted)");
        } else {
            out.push_str(&format!(" (dry run, would post: {})", planned.join(", ")));
        }
    }
    if let Some(e) = &r.error {
        out.push_str(&format!(": {e}"));
    }
    out
}

/// Session log lines for the terminal, each with `prefix`. A run whose
/// target stays hidden logs the same refusal on every capture, so repeats
/// in a row print once with a count.
pub fn log_lines(prefix: &str, log: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut runs: Vec<(String, usize)> = Vec::new();
    for line in log {
        match runs.last_mut() {
            Some((last, n)) if *last == line => *n += 1,
            _ => runs.push((line, 1)),
        }
    }
    runs.into_iter()
        .map(|(line, n)| match n {
            1 => format!("{prefix}: {line}"),
            n => format!("{prefix}: {line} (x{n})"),
        })
        .collect()
}

/// Answer the brain until the task ends. `Ok` when it is done or the user
/// pressed Esc twice (their own stop, reported as a line); an error when the
/// brain stopped it or `budget` ran out. Polls take the remaining budget, so a
/// huge `--seconds` never overflows an `Instant`.
/// Hands-free: keep the microphone open and the session live. Each finished
/// utterance (`voice::Vad`) goes to the brain whole, marked hands-free; the
/// brain starts a task only for speech addressed to WinDive, and its
/// commands run in this same loop. What the brain heard, results, what it
/// says and its errors are shown as they come.
fn hands_free<T: Transport>(
    c: &mut Client<T>,
    listen: Listen,
    mut go_on: Agent,
    shown: &mut Shown,
    output: &mut impl FnMut(String),
) -> Result<(), String> {
    let Listen {
        mut mic, mut hand_off, ..
    } = listen;
    let agent = hand_off.is_some();
    let mut vad = crate::voice::Vad::default();
    // When the person stopped talking, for the timing line: until the brain
    // says what it heard, then until the first step runs.
    let mut stopped_talking: Option<Instant> = None;
    let mut heard_after: Option<Duration> = None;
    while go_on() {
        c.poll_user()?;
        if c.stopped() {
            return Ok(());
        }
        match mic(Duration::ZERO)? {
            Heard::Audio(pcm) => {
                // Sent while the person talks, so the brain can transcribe
                // in the pause at the end, before the utterance is over.
                for event in vad.feed_live(&pcm) {
                    match event {
                        crate::voice::Live::Audio(a) => {
                            for piece in a.chunks(crate::voice::RATE) {
                                c.send_audio(piece)?;
                            }
                        }
                        crate::voice::Live::End => {
                            c.end_audio_hands_free(agent)?;
                            let quiet = SPEECH_FRAME * crate::voice::END_FRAMES;
                            stopped_talking = Instant::now().checked_sub(quiet).or(Some(Instant::now()));
                            heard_after = None;
                        }
                        crate::voice::Live::Discard => c.discard_audio()?,
                    }
                }
            }
            Heard::Nothing => {}
            Heard::Ended => return Err("the microphone stopped".into()),
        }
        c.pump(TICK)?;
        let (mut acted, mut heard_now) = (false, false);
        shown.flush(c, &mut |line: String| {
            acted |= line.starts_with("c_");
            heard_now |= line.starts_with(HEARD_PREFIX);
            output(line)
        });
        if heard_now && heard_after.is_none() {
            heard_after = stopped_talking.map(|t| t.elapsed());
        }
        if acted && let (Some(at), Some(heard)) = (stopped_talking.take(), heard_after.take()) {
            output(timing_line(heard, at.elapsed()));
        }
        for h in std::mem::take(&mut c.heard) {
            if h.answer.is_none() && h.stop.is_none() {
                heard_after = stopped_talking.map(|t| t.elapsed());
            }
            if let Some(yes) = h.answer {
                output(format!("{ANSWERED_PREFIX}{}", if yes { "yes" } else { "no" }));
                continue;
            }
            output(format!("{HEARD_PREFIX}{}", h.text));
            if let Some(take) = &mut hand_off {
                take(&h.text, h.stop == Some(true));
            }
        }
        for line in log_lines("log", c.log.drain(..)) {
            output(line);
        }
        if c.stopped() {
            return Ok(());
        }
        c.capture_live()?;
    }
    Ok(())
}

/// Live mode: the microphone streams to the brain's live model the whole
/// time, and the screen streams as it changes (up to 5 frames a second; the
/// brain paces what reaches the model). The model sees and hears at once,
/// acts mid-sentence, and keeps watching while its steps run. What it says
/// comes back as text: `say: ` lines the tray shows or speaks. Ends with
/// `go_on`, Stop, Esc twice, or when the brain turns live mode off.
fn live<T: Transport>(
    c: &mut Client<T>,
    listen: Listen,
    mut go_on: Agent,
    shown: &mut Shown,
    output: &mut impl FnMut(String),
) -> Result<(), String> {
    let Listen { mut mic, .. } = listen;
    c.live_start(false)?;
    let asked = Instant::now();
    let mut on = false;
    // What the person is saying: Gemini sends it in pieces and seldom marks
    // the end, so it is shown once it stops growing (or the model answers).
    let mut saying: Option<(String, Instant)> = None;
    let outcome = loop {
        if !go_on() {
            break Ok(());
        }
        c.poll_user()?;
        if c.stopped() {
            break Ok(());
        }
        match mic(Duration::ZERO)? {
            // Nothing is sent before the model is there to hear it.
            Heard::Audio(pcm) if on => {
                for piece in pcm.chunks(crate::voice::RATE) {
                    c.send_audio(piece)?;
                }
            }
            Heard::Audio(_) | Heard::Nothing => {}
            Heard::Ended => break Err("the microphone stopped".into()),
        }
        c.pump(TICK)?;
        if let Some(state) = c.live_state.take() {
            if state.on {
                on = true;
                output(live_ready(state.provider.as_deref().unwrap_or("the live model")));
            } else {
                let why = state.error.unwrap_or_else(|| "it was turned off".into());
                break Err(format!("live mode: {why}"));
            }
        }
        if !on && asked.elapsed() > LIVE_CONNECT {
            break Err("live mode: the live model did not connect".into());
        }
        let mut answered = !c.results.is_empty() && shown.results < c.results.len();
        for t in std::mem::take(&mut c.transcripts) {
            let text = t.text.trim().to_string();
            match t.role {
                windive_protocol::brain::Speaker::User if !text.is_empty() => {
                    if t.is_final == Some(true) {
                        saying = None;
                        output(format!("{HEARD_PREFIX}{text}"));
                    } else {
                        saying = Some((text.clone(), Instant::now()));
                    }
                }
                windive_protocol::brain::Speaker::Agent => answered = true,
                _ => {}
            }
            if t.role == windive_protocol::brain::Speaker::Agent && t.is_final == Some(true) && !text.is_empty() {
                if let Some((heard, _)) = saying.take() {
                    output(format!("{HEARD_PREFIX}{heard}"));
                }
                output(format!("say: {text}"));
            }
        }
        // A spoken yes or no answered a held step (the session already
        // replied); the tray closes its prompt on this line.
        for h in std::mem::take(&mut c.heard) {
            if let Some(yes) = h.answer {
                output(format!("{ANSWERED_PREFIX}{}", if yes { "yes" } else { "no" }));
            }
        }
        if saying
            .as_ref()
            .is_some_and(|(_, at)| answered || at.elapsed() >= HEARD_SETTLE)
            && let Some((heard, _)) = saying.take()
        {
            output(format!("{HEARD_PREFIX}{heard}"));
        }
        shown.flush(c, output);
        for line in log_lines("log", c.log.drain(..)) {
            output(line);
        }
        if c.stopped() {
            break Ok(());
        }
        c.capture_live()?;
    };
    let _ = c.live_stop();
    let _ = c.pump(Duration::from_millis(100));
    outcome
}

/// One analysis frame of the hands-free detector.
const SPEECH_FRAME: Duration = Duration::from_millis(20);

/// Hands-free: how soon after the person stopped talking WinDive knew what
/// they said, and when its first step ran.
pub fn timing_line(heard: Duration, acted: Duration) -> String {
    format!(
        "{TIMING_PREFIX}understood {:.1} s after you stopped talking, first step at {:.1} s",
        heard.as_secs_f64(),
        acted.as_secs_f64()
    )
}

/// The start of a hands-free timing line.
pub const TIMING_PREFIX: &str = "⏱ ";

/// How long a run loop waits for the brain before it polls the user and the
/// live capture again: changed frames go out at most LIVE_GAP + TICK apart.
const TICK: Duration = Duration::from_millis(50);

/// An agent drives the session through the brain: answer its commands and
/// keep frames coming (live, as during a task) until `go_on` says stop, Esc
/// twice, or the brain closes the session.
fn hold_for_agent<T: Transport>(
    c: &mut Client<T>,
    mut go_on: Agent,
    progress: &mut impl FnMut(&Client<T>),
) -> Result<(), String> {
    while go_on() {
        c.poll_user()?;
        if c.stopped() {
            return Ok(());
        }
        c.pump(TICK)?;
        progress(c);
        if c.stopped() {
            return Ok(());
        }
        c.capture_live()?;
    }
    Ok(())
}

fn wait_for_task<T: Transport>(
    c: &mut Client<T>,
    budget: Duration,
    mut elapsed: impl FnMut() -> Duration,
    refused: &[&str],
    progress: &mut impl FnMut(&Client<T>),
) -> Result<(), String> {
    loop {
        let remaining = budget.saturating_sub(elapsed());
        if remaining.is_zero() {
            break;
        }
        c.poll_user()?;
        if c.stopped() {
            return Ok(());
        }
        let event = c.pump(remaining.min(TICK))?;
        progress(c);
        if c.stopped() {
            return Ok(()); // Esc twice while a batch ran
        }
        match event {
            Some(BrainEvent::TaskUpdated(t)) => match t.state.as_str() {
                "done" => return Ok(()),
                "stopped" => return Err("task stopped".into()),
                _ => {}
            },
            // The brain refused the request before any task existed: no task
            // will ever end, so stop now with its words instead of waiting
            // out --seconds and saying "timed out".
            Some(BrainEvent::Error(e)) if refused.contains(&e.code.as_str()) => return Err(e.message),
            _ => {}
        }
        // A read can cross the task timeout.
        if elapsed() >= budget {
            break;
        }
        // Live frames: a changed screen goes out within a tick, so the
        // brain sees each action's effect as soon as it shows.
        c.capture_live()?;
    }
    Err(TASK_TIMEOUT.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_result_line_says_what_the_command_was_and_what_a_dry_run_would_post() {
        let r = |ok, error: Option<&str>, observed| CommandResult {
            cmd_id: "c_1".into(),
            ok,
            at: 0.0,
            error: error.map(String::from),
            observed,
        };
        let dry = r(
            true,
            None,
            Some(serde_json::json!({"via": "dry-run", "planned": ["mouse_move(10,20)", "mouse_down(left)"]})),
        );
        assert_eq!(
            result_line(&dry, Some("click 10 20")),
            "c_1 ok=true click 10 20 (dry run, would post: mouse_move(10,20), mouse_down(left))"
        );
        let noop = r(true, None, Some(serde_json::json!({"via": "noop"})));
        assert_eq!(result_line(&noop, Some("wait 200")), "c_1 ok=true wait 200");
        let failed = r(false, Some("off_target_window"), None);
        assert_eq!(
            result_line(&failed, Some("press enter")),
            "c_1 ok=false press enter: off_target_window"
        );
        assert_eq!(result_line(&failed, None), "c_1 ok=false: off_target_window");
    }

    #[test]
    fn log_lines_prefix_each_line_and_count_repeats() {
        // public #907: a hidden Private-mode target logs one refusal per
        // capture; the exit print says it once with a count.
        let log = [
            "no frame: NoTargetWindow",
            "no frame: NoTargetWindow",
            "brain error x: y",
            "no frame: NoTargetWindow",
        ];
        assert_eq!(
            log_lines("log", log.map(String::from)),
            [
                "log: no frame: NoTargetWindow (x2)",
                "log: brain error x: y",
                "log: no frame: NoTargetWindow",
            ]
        );
        assert!(log_lines("capture", Vec::new()).is_empty());
    }

    #[test]
    fn a_session_with_an_owner_token_needs_the_brains_matching_proof() {
        use crate::protocol::{encode, ev};
        use crate::transport::{Incoming, mem_pair};
        use serde_json::{Value, json};

        let token = "k".repeat(64);
        // `answer`: what the brain puts in owner_proof for the nonce it got.
        let start = |answer: fn(&str, &str) -> Option<String>| {
            let (transport, mut brain) = mem_pair();
            let brain_token = token.clone();
            let brain_side = std::thread::spawn(move || {
                let Ok(Some(Incoming::Text(create))) = brain.recv(Duration::from_secs(5)) else {
                    panic!("no session.create");
                };
                let create: Value = serde_json::from_str(&create).unwrap();
                let data = &create["data"];
                let nonce = data["owner_nonce"].as_str().unwrap().to_string();
                assert_eq!(nonce.len(), 64);
                assert_eq!(
                    data["owner_proof"].as_str().unwrap(),
                    owner::proof(&brain_token, owner::Role::App, &nonce),
                    "the client proves the token, never sends it"
                );
                assert!(!create.to_string().contains(&brain_token));
                let mut created = json!({"session": "s_1", "brain": "test"});
                if let Some(p) = answer(&brain_token, &nonce) {
                    created["owner_proof"] = p.into();
                }
                brain
                    .send_text(encode(ev::SESSION_CREATED, Some("s_1"), 0.0, 1, &created))
                    .unwrap();
            });
            let mut cfg = ClientConfig::new("test");
            cfg.owner_token = Some(token.clone());
            let mut c = Client::new(cfg, transport, fakes::backends(None).0);
            let result = c.start(Duration::from_secs(5)).map(|_| ());
            brain_side.join().unwrap();
            result
        };
        assert_eq!(start(|t, n| Some(owner::proof(t, owner::Role::Brain, n))), Ok(()));
        let not_ours = Err(crate::session::NOT_OURS.to_string());
        assert_eq!(start(|_, _| None), not_ours, "a brain without the token");
        // The app's proof sent back (a replay) is not the brain's.
        assert_eq!(start(|t, n| Some(owner::proof(t, owner::Role::App, n))), not_ours);
    }

    #[test]
    fn nothing_the_brain_sends_before_its_proof_is_acted_on() {
        use crate::protocol::{encode, ev};
        use crate::transport::{Incoming, mem_pair};
        use serde_json::{Value, json};

        let token = "k".repeat(64);
        let (transport, mut brain) = mem_pair();
        let brain_token = token.clone();
        let brain_side = std::thread::spawn(move || {
            let Ok(Some(Incoming::Text(create))) = brain.recv(Duration::from_secs(5)) else {
                panic!("no session.create");
            };
            let create: Value = serde_json::from_str(&create).unwrap();
            let nonce = create["data"]["owner_nonce"].as_str().unwrap().to_string();
            // Before session.created: a click, an element query and a
            // confirmation. A brain that is not ours must not get any of them run.
            let click = json!({"cmds": [{"cmd_id": "c_1", "line": "click 10 10", "mode": "background"}]});
            brain
                .send_text(encode(ev::COMMANDS, Some("s_1"), 0.0, 1, &click))
                .unwrap();
            let query = json!({"query_id": "q_1"});
            brain
                .send_text(encode(ev::AX_QUERY, Some("s_1"), 0.0, 2, &query))
                .unwrap();
            let confirm = json!({"confirm_id": "k_1", "summary": "send it", "countdown_s": 5.0});
            brain
                .send_text(encode(ev::CONFIRM_REQUEST, Some("s_1"), 0.0, 3, &confirm))
                .unwrap();
            let proof = owner::proof(&brain_token, owner::Role::Brain, &nonce);
            let created = json!({"session": "s_1", "brain": "test", "owner_proof": proof});
            brain
                .send_text(encode(ev::SESSION_CREATED, Some("s_1"), 0.0, 4, &created))
                .unwrap();
            // Everything the client sent after its session.create.
            let mut sent = Vec::new();
            while let Ok(Some(Incoming::Text(t))) = brain.recv(Duration::from_millis(300)) {
                sent.push(t);
            }
            sent
        });
        let (backends, h) = fakes::backends(Some(FAKE_TARGET));
        let mut cfg = ClientConfig::new("test");
        cfg.owner_token = Some(token);
        cfg.mode = Mode::Background;
        cfg.confirm = crate::safety::ConfirmPolicy::Approve;
        let mut c = Client::new(cfg, transport, backends);
        let created = c.start(Duration::from_secs(5)).unwrap();
        assert_eq!(created.session, "s_1");
        drop(c);
        let sent = brain_side.join().unwrap();
        assert!(sent.is_empty(), "nothing went back to the brain: {sent:?}");
        assert!(h.posted.borrow().is_empty(), "no input was posted");
        assert!(h.ax_reads.borrow().is_empty(), "no element table was read");
    }

    #[test]
    fn a_brain_that_serves_another_windive_is_named_plainly() {
        use crate::session::ANOTHER_WINDIVE;
        assert_eq!(exit_code(Err(ANOTHER_WINDIVE.into())), ANOTHER_WINDIVE_EXIT);
        assert_eq!(exit_code(Err("cannot reach the brain: refused".into())), 1);
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    /// What a stub brain received: frames, and the kinds of text messages.
    struct Received {
        /// Screen frames.
        frames: usize,
        /// Push-to-talk audio received, in bytes.
        audio: usize,
        kinds: Vec<String>,
        /// The data of each `input.audio.end`.
        audio_ends: Vec<serde_json::Value>,
    }

    /// A WebSocket brain on a free loopback port that answers
    /// `session.created` with `created` and ends any task at once.
    fn stub_brain(created: serde_json::Value) -> (String, std::thread::JoinHandle<Received>) {
        use crate::protocol::{encode, ev};
        use tungstenite::Message;

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}/v1/session", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let mut ws = tungstenite::accept(stream).unwrap();
            let mut got = Received {
                frames: 0,
                audio: 0,
                kinds: Vec::new(),
                audio_ends: Vec::new(),
            };
            while let Ok(msg) = ws.read() {
                match msg {
                    Message::Binary(b) => match crate::media::decode(&b).unwrap() {
                        (crate::media::MediaKind::AudioIn, _, _, pcm) => got.audio += pcm.len(),
                        _ => got.frames += 1,
                    },
                    Message::Text(text) => {
                        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
                        let kind = v["type"].as_str().unwrap_or_default().to_string();
                        if kind == ev::INPUT_AUDIO_END {
                            got.audio_ends.push(v["data"].clone());
                        }
                        let reply = match kind.as_str() {
                            ev::SESSION_CREATE => Some(encode(ev::SESSION_CREATED, Some("s_1"), 0.0, 1, &created)),
                            ev::INPUT_TEXT_APPEND => {
                                let task = serde_json::json!({"task_id": 1, "state": "done", "title": "t"});
                                Some(encode(ev::TASK_UPDATED, Some("s_1"), 1.0, 2, &task))
                            }
                            // The brain transcribed the recording: its task's
                            // title is what it heard.
                            ev::INPUT_AUDIO_END => {
                                let task =
                                    serde_json::json!({"task_id": 1, "state": "done", "title": "open the settings"});
                                Some(encode(ev::TASK_UPDATED, Some("s_1"), 1.0, 2, &task))
                            }
                            _ => None,
                        };
                        got.kinds.push(kind);
                        if let Some(reply) = reply {
                            ws.send(Message::text(reply)).unwrap();
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            got
        });
        (url, handle)
    }

    fn anthropic_brain() -> serde_json::Value {
        serde_json::json!({
            "session": "s_1", "brain": "windive/0.2",
            "provider": "anthropic:claude-sonnet-5", "decider": "local", "stt": "off", "voice_local": false
        })
    }

    /// The hooks of a real run, with a consent gate that answers `answers`
    /// in order and records each question.
    fn real_hooks(
        path: &std::path::Path,
        answers: &[Option<&str>],
    ) -> (RunHooks, std::rc::Rc<std::cell::RefCell<Vec<String>>>) {
        let asked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let log = asked.clone();
        let mut answers: Vec<Option<String>> = answers.iter().rev().map(|a| a.map(String::from)).collect();
        let gate = consent::Gate::new(
            Some(path.to_path_buf()),
            false,
            Box::new(move |q: &str| {
                log.borrow_mut().push(q.to_string());
                answers.pop().flatten()
            }),
        );
        let hooks = RunHooks {
            consent: Some(gate),
            ..RunHooks::fake()
        };
        (hooks, asked)
    }

    fn consent_file(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("windive-runner-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join(consent::FILE)
    }

    #[test]
    fn a_bare_launch_connects_and_sends_no_frame() {
        // The Linux menu entry runs `windive` with no arguments: it used to
        // send one full-screen frame before looking at --text.
        let (url, brain) = stub_brain(anthropic_brain());
        let a = parse_args(&s(&["--brain", &url])).unwrap();
        let path = consent_file("bare");
        let (hooks, asked) = real_hooks(&path, &[]);
        let mut out = Vec::new();
        run_with_output("test", &a, fakes::backends(None).0, hooks, |l| out.push(l)).unwrap();
        let got = brain.join().unwrap();
        assert_eq!(got.frames, 0, "{out:?}");
        assert_eq!(got.kinds, [crate::protocol::ev::SESSION_CREATE]);
        assert!(
            out.iter().any(|l| l.starts_with("connected, no screen sent")),
            "{out:?}"
        );
        assert!(asked.borrow().is_empty(), "nothing to consent to");
    }

    /// A recording that yields `parts` in order, then ends.
    fn recording(parts: Vec<Heard>) -> Speech {
        let mut parts = parts.into_iter();
        Box::new(move |_| Ok(parts.next().unwrap_or(Heard::Ended)))
    }

    #[test]
    fn a_spoken_request_streams_the_recording_ends_it_and_shows_what_was_heard() {
        let (url, brain) = stub_brain(anthropic_brain());
        let a = parse_args(&s(&["--brain", &url, "--seconds", "5"])).unwrap();
        let path = consent_file("spoken");
        let (mut hooks, asked) = real_hooks(&path, &[Some("y")]);
        hooks.speech = Some(recording(vec![
            Heard::Audio(vec![0; 4800]),
            Heard::Nothing,
            Heard::Audio(vec![1; 4800]),
        ]));
        let mut out = Vec::new();
        run_with_output("test", &a, fakes::backends(None).0, hooks, |l| out.push(l)).unwrap();
        let got = brain.join().unwrap();
        assert_eq!(asked.borrow().len(), 1, "consent before anything is shared: {out:?}");
        assert_eq!(got.audio, 9600, "{out:?}");
        assert!(got.frames >= 1, "the planner sees the screen: {out:?}");
        assert!(got.kinds.iter().any(|k| k == crate::protocol::ev::INPUT_AUDIO_END));
        assert!(!got.kinds.iter().any(|k| k == crate::protocol::ev::INPUT_TEXT_APPEND));
        assert!(out.iter().any(|l| l == "sent 0.2 s of speech to the brain"), "{out:?}");
        assert!(out.iter().any(|l| l == "heard: open the settings"), "{out:?}");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn an_agent_session_asks_first_then_keeps_frames_coming_until_it_is_ended() {
        let (url, brain) = stub_brain(anthropic_brain());
        let a = parse_args(&s(&["--brain", &url, "--seconds", "5"])).unwrap();
        let path = consent_file("agent");
        let (mut hooks, asked) = real_hooks(&path, &[Some("y")]);
        let start = Instant::now();
        hooks.agent = Some(Box::new(move || start.elapsed() < Duration::from_millis(2500)));
        let mut out = Vec::new();
        run_with_output("test", &a, fakes::backends(None).0, hooks, |l| out.push(l)).unwrap();
        let got = brain.join().unwrap();
        assert_eq!(asked.borrow().len(), 1, "consent before anything is shared: {out:?}");
        assert!(out.iter().any(|l| l == AGENT_READY), "{out:?}");
        assert!(
            got.frames >= 3,
            "a frame a second while the agent may drive: {} {out:?}",
            got.frames
        );
        assert!(
            !got.kinds.iter().any(|k| k == crate::protocol::ev::INPUT_TEXT_APPEND),
            "no request of its own"
        );
        assert_eq!(got.audio, 0);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn hands_free_sends_each_utterance_marked_and_keeps_listening_until_ended() {
        // Speech, a pause, more speech, then room noise: two utterances, each
        // sent whole and marked hands-free, and the session stays open.
        fn tone(ms: usize, amp: f64) -> Vec<u8> {
            (0..crate::voice::RATE * ms / 1000)
                .flat_map(|i| ((amp * (i as f64 * 0.0576).sin()) as i16).to_le_bytes())
                .collect()
        }
        let speech = || {
            let mut v = Vec::new();
            for _ in 0..4 {
                v.extend(tone(200, 6000.0));
                v.extend(tone(60, 20.0));
            }
            v
        };
        let (url, brain) = stub_brain(anthropic_brain());
        let a = parse_args(&s(&["--brain", &url, "--seconds", "5"])).unwrap();
        let path = consent_file("hands-free");
        let (mut hooks, asked) = real_hooks(&path, &[Some("y")]);
        let mut parts = vec![
            Heard::Audio(tone(600, 20.0)),
            Heard::Audio(speech()),
            Heard::Audio(tone(1000, 20.0)),
            Heard::Nothing,
            Heard::Audio(speech()),
            Heard::Audio(tone(1000, 20.0)),
        ]
        .into_iter();
        hooks.listen = Some(Listen {
            live: false,
            mic: Box::new(move |_| Ok(parts.next().unwrap_or(Heard::Nothing))),
            hand_off: None,
        });
        let start = Instant::now();
        hooks.agent = Some(Box::new(move || start.elapsed() < Duration::from_millis(1500)));
        let mut out = Vec::new();
        run_with_output("test", &a, fakes::backends(None).0, hooks, |l| out.push(l)).unwrap();
        let got = brain.join().unwrap();
        assert_eq!(asked.borrow().len(), 1, "consent before anything is shared: {out:?}");
        assert!(out.iter().any(|l| l == HANDS_FREE_READY), "{out:?}");
        assert_eq!(
            got.audio_ends,
            vec![serde_json::json!({"hands_free": true}); 2],
            "{out:?}"
        );
        // Each utterance whole: its 300 ms lead-in, the speech and the pause.
        assert!(got.audio > 2 * 24_000 * 2, "{} bytes", got.audio);
        assert!(out.iter().any(|l| l == "heard: open the settings"), "{out:?}");
        assert!(got.frames >= 1);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_typed_request_never_says_heard() {
        let (url, brain) = stub_brain(anthropic_brain());
        let a = parse_args(&s(&["--brain", &url, "--text", "hi", "--seconds", "5"])).unwrap();
        let path = consent_file("typed");
        let (hooks, _) = real_hooks(&path, &[Some("y")]);
        let mut out = Vec::new();
        run_with_output("test", &a, fakes::backends(None).0, hooks, |l| out.push(l)).unwrap();
        brain.join().unwrap();
        assert!(!out.iter().any(|l| l.starts_with(HEARD_PREFIX)), "{out:?}");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn half_a_sample_is_refused_before_it_reaches_the_brain() {
        let (url, brain) = stub_brain(anthropic_brain());
        let a = parse_args(&s(&["--brain", &url, "--seconds", "5"])).unwrap();
        let path = consent_file("odd");
        let (mut hooks, _) = real_hooks(&path, &[Some("y")]);
        hooks.speech = Some(recording(vec![Heard::Audio(vec![0; 3])]));
        let err = run_with_output("test", &a, fakes::backends(None).0, hooks, |_| {}).unwrap_err();
        assert!(err.contains("half a PCM16 sample"), "{err}");
        let got = brain.join().unwrap();
        assert_eq!(got.audio, 0);
        assert!(!got.kinds.iter().any(|k| k == crate::protocol::ev::INPUT_AUDIO_END));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_real_run_names_the_recipients_and_waits_for_a_yes_before_the_first_frame() {
        let path = consent_file("ask");
        let args = |url: &str| parse_args(&s(&["--brain", url, "--text", "hi", "--seconds", "5"])).unwrap();

        // No one answers (no terminal): no frame, no request.
        let (url, brain) = stub_brain(anthropic_brain());
        let (hooks, asked) = real_hooks(&path, &[None]);
        let err = run_with_output("test", &args(&url), fakes::backends(None).0, hooks, |_| {}).unwrap_err();
        let got = brain.join().unwrap();
        assert!(err.starts_with("no screen sent"), "{err}");
        assert_eq!(got.frames, 0);
        assert_eq!(got.kinds, [crate::protocol::ev::SESSION_CREATE]);
        assert!(asked.borrow()[0].contains("to Anthropic"), "{:?}", asked.borrow());
        assert!(!path.exists());

        // Enter: the frame and the request go out, and the yes is kept.
        let (url, brain) = stub_brain(anthropic_brain());
        let (hooks, _) = real_hooks(&path, &[Some("\n")]);
        let mut out = Vec::new();
        run_with_output("test", &args(&url), fakes::backends(None).0, hooks, |l| out.push(l)).unwrap();
        let got = brain.join().unwrap();
        assert!(got.frames >= 1, "{out:?}");
        assert!(out.contains(&"consent: accepted for Anthropic".to_string()), "{out:?}");

        // The same recipients on the next run: no question.
        let (url, brain) = stub_brain(anthropic_brain());
        let (hooks, asked) = real_hooks(&path, &[]);
        run_with_output("test", &args(&url), fakes::backends(None).0, hooks, |_| {}).unwrap();
        assert!(brain.join().unwrap().frames >= 1);
        assert!(asked.borrow().is_empty());

        // A hosted safety check adds OpenAI: ask again before any frame.
        let mut more = anthropic_brain();
        more["decider"] = "openai:gpt-6-luna".into();
        let (url, brain) = stub_brain(more);
        let (hooks, asked) = real_hooks(&path, &[Some("n\n")]);
        let err = run_with_output("test", &args(&url), fakes::backends(None).0, hooks, |_| {}).unwrap_err();
        assert_eq!(err, "no screen sent: you did not accept");
        assert_eq!(brain.join().unwrap().frames, 0);
        assert!(asked.borrow()[0].contains("OpenAI is new"), "{:?}", asked.borrow());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn yes_is_a_flag() {
        assert!(parse_args(&s(&["--yes"])).unwrap().yes);
        assert!(!parse_args(&s(&[])).unwrap().yes);
    }

    #[test]
    fn a_refused_request_ends_at_once_with_the_brains_words() {
        use crate::protocol::{encode, ev};
        use crate::transport::mem_pair;
        use serde_json::json;

        let cases = [
            (
                "windive-windows/0.2",
                "missing_key",
                "No key for OpenRouter. Run setx OPENROUTER_API_KEY <your key> in a terminal, then start WinDive again.",
            ),
            (
                "windive-linux/0.2",
                "missing_key",
                "No key for OpenRouter. Run export OPENROUTER_API_KEY=<your key>, then start WinDive from that terminal.",
            ),
            (
                "windive-linux/0.2",
                "dry_run_only",
                "The demo model only runs in dry run.",
            ),
        ];
        for (client, code, message) in cases {
            let (transport, mut brain) = mem_pair();
            let mut c = Client::new(ClientConfig::new(client), transport, fakes::backends(None).0);
            let created = json!({"session": "s_1", "brain": "test"});
            brain
                .send_text(encode(ev::SESSION_CREATED, Some("s_1"), 0.0, 1, &created))
                .unwrap();
            c.start(Duration::from_secs(1)).unwrap();
            let error = json!({"code": code, "message": message});
            brain.send_text(encode(ev::ERROR, Some("s_1"), 1.0, 2, &error)).unwrap();
            // The clock stands still for a few reads: without the fix the
            // loop waits out the whole budget and says "timed out".
            let budget = Duration::from_secs(30);
            let mut clock = [0, 0, 0, 0].into_iter().map(Duration::from_secs);
            let outcome = wait_for_task(
                &mut c,
                budget,
                || clock.next().unwrap_or(budget),
                &REFUSED_REQUEST,
                &mut |_| {},
            );
            assert_eq!(outcome, Err(message.to_string()), "{client} {code}");
        }
    }

    #[test]
    fn refresh_only_while_the_task_is_pending() {
        use crate::protocol::{encode, ev};
        use crate::transport::mem_pair;
        use serde_json::json;

        let check = |states: &[&str], seconds, expected, frames| {
            let (transport, mut brain) = mem_pair();
            let (backends, h) = fakes::backends(Some(FAKE_TARGET));
            let mut cfg = ClientConfig::new("test");
            cfg.scope = CaptureScope::Private {
                display: 1,
                binding: FAKE_TARGET,
                name: "Fixture".into(),
            };
            let mut c = Client::new(cfg, transport, backends);
            let created = json!({"session": "s_1", "brain": "test"});
            brain
                .send_text(encode(ev::SESSION_CREATED, Some("s_1"), 0.0, 1, &created))
                .unwrap();
            c.start(Duration::from_secs(1)).unwrap();
            c.capture_once().unwrap();
            for (i, state) in states.iter().enumerate() {
                let task = json!({"task_id": 1, "state": state, "title": "test"});
                brain
                    .send_text(encode(ev::TASK_UPDATED, Some("s_1"), 1.0, i as u64 + 2, &task))
                    .unwrap();
            }
            // Live capture paces itself on the session's own clock: let a
            // heartbeat fall due, so a pending task's loop captures again.
            std::thread::sleep(crate::session::HEARTBEAT + Duration::from_millis(10));
            let budget = Duration::from_secs(seconds);
            let mut clock = [0, 1, 1, 1].into_iter().map(Duration::from_secs);
            let outcome = wait_for_task(
                &mut c,
                budget,
                || clock.next().unwrap_or(budget),
                &REFUSED_REQUEST,
                &mut |_| {},
            );
            assert_eq!(outcome, expected);
            assert_eq!(*h.grabs.borrow(), frames);
            assert_eq!(h.ax_reads.borrow().len(), frames as usize);
        };
        check(&["done"], u64::MAX, Ok(()), 1);
        check(&["stopped"], 2, Err("task stopped".into()), 1);
        check(&["active"], 1, Err(TASK_TIMEOUT.into()), 1);
        check(&["active", "done"], 2, Ok(()), 2);
    }

    #[test]
    fn dry_run_is_the_default_and_drive_is_refused() {
        let a = parse_args(&s(&["--fake", "--text", "hi"])).unwrap();
        assert_eq!(
            (a.mode, a.fake, a.brain.as_str()),
            (Mode::DryRun, true, DEFAULT_BRAIN_URL)
        );
        assert!(parse_args(&s(&["--text", "  "])).is_err());
        assert!(parse_args(&s(&["--mode", "drive"])).is_err());
        assert!(
            parse_args(&s(&["--mode", "background"]))
                .unwrap_err()
                .contains("--private"),
            "full screen binds no app, so background could never act"
        );
        for mode in ["dry-run", "guide"] {
            assert!(parse_args(&s(&["--mode", mode])).is_ok(), "{mode} needs no --private");
        }
        assert!(parse_args(&s(&["--mode"])).is_err());
        assert!(parse_args(&s(&["--bogus"])).is_err());
        assert_eq!(
            parse_args(&s(&["--mode", "background", "--private", "FixtureApp"]))
                .unwrap()
                .private
                .as_deref(),
            Some("FixtureApp")
        );
    }
}
