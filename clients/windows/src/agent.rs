//! Claude Code as the hands-free brain: the person's own Claude Code, run
//! headless (`claude -p`) the way they would run it themselves, with only
//! WinDive's MCP tools. One process stays up for the whole hands-free
//! session (stream-json in and out), so each spoken request goes straight
//! in, the conversation carries over ("now close it"), and the MCP server
//! is already connected.
//!
//! It acts through the brain like any MCP agent: every line passes
//! WinDive's safety gate, held steps ask the person, and Stop or Esc twice
//! stops it. "Stop" spoken ends the running turn; the next request resumes
//! the same conversation.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

/// The WinDive tools Claude Code may use, all through the safety gate.
pub const TOOLS: [&str; 4] = [
    "mcp__windive__windive_observe",
    "mcp__windive__windive_act",
    "mcp__windive__windive_decide",
    "mcp__windive__windive_stop",
];

/// What Claude Code is told on top of its own system prompt.
pub const BRIEF: &str = "You are the voice-driven brain of WinDive on the user's Windows PC. Each user message \
is a transcript of what they just said. Do it on their PC with the windive tools only: windive_observe shows \
the screen (a JPEG; coordinates are its pixels), windive_act runs command lines in order: `click X Y`, \
`click X Y right`, `double X Y`, `move X Y`, `drag X1 Y1 X2 Y2`, `scroll X Y DX DY`, `type \"text\"`, \
`press ctrl+s` (keys joined by +: enter, tab, esc, win, alt+tab, ...), `wait MS`. To open an app: `press win`, \
`wait 400`, `type \"Excel\"`, `press enter`. In a browser, ctrl+l focuses the address bar. Be fast: observe once, \
then put several lines in one act when the outcome is predictable, and observe again only to check or decide. \
windive_act returns once the screen has settled, so never end an act with a wait, and keep waits inside an act \
short (300-600). After an act whose outcome you can predict, answer at once without observing. To wait for \
something to happen (an opponent's move, a page or download finishing), never act just to wait: call \
windive_observe with wait_change_s (up to 20) and, when only one area matters, region [x0, y0, x1, y1] around \
it (a chess board, not its clock); it returns the moment that area changes. In a timed game every second counts: \
make your move, then observe with wait_change_s and the board as region, and keep thinking short. WinDive's \
safety gate may ask the user \
before risky steps; a denied line means stop and say so. When done, answer in one short spoken sentence (it is \
read aloud: no markdown, no lists). If the request is unclear, ask one short question.";

/// What the agent did, for the person.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Started: the conversation's id (kept for resuming after a stop).
    Ready(String),
    /// It looked at the screen, or used another tool (its short name).
    Tool(String),
    /// The turn ended: its answer, to show and say.
    Reply(String),
    /// The turn failed, or the process ended.
    Failed(String),
}

/// Find `claude` on PATH: a native install (claude.exe) or npm's claude.cmd.
pub fn find_claude() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        for name in ["claude.exe", "claude.cmd"] {
            let p = dir.join(name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// The MCP config that gives Claude Code WinDive's server on this brain.
pub fn mcp_config(python: &Path, port: u16) -> Value {
    json!({"mcpServers": {"windive": {
        "command": python.to_string_lossy(),
        "args": ["-I", "-B", "-m", "windive.cli", "mcp"],
        "env": {"WINDIVE_PORT": port.to_string()},
    }}})
}

/// `claude` arguments: headless, stream-json both ways, only WinDive's
/// tools (no shell, no file edits), resuming `resume` when set.
pub fn args(config: &Path, model: Option<&str>, resume: Option<&str>) -> Vec<String> {
    let mut a: Vec<String> = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--strict-mcp-config",
        "--mcp-config",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    a.push(config.to_string_lossy().into_owned());
    a.push("--tools".into());
    a.push(String::new());
    a.push("--allowedTools".into());
    a.push(TOOLS.join(","));
    a.push("--append-system-prompt".into());
    a.push(BRIEF.into());
    if let Some(m) = model {
        a.push("--model".into());
        a.push(m.into());
    }
    if let Some(id) = resume {
        a.push("--resume".into());
        a.push(id.into());
    }
    a
}

/// One spoken request as a stream-json user message line.
pub fn user_line(text: &str) -> String {
    json!({"type": "user", "message": {"role": "user", "content": text}}).to_string()
}

/// Read one stream-json line from Claude Code.
pub fn parse(line: &str) -> Option<Event> {
    let v: Value = serde_json::from_str(line).ok()?;
    match v["type"].as_str()? {
        "system" if v["subtype"] == "init" => Some(Event::Ready(v["session_id"].as_str()?.to_string())),
        "assistant" => v["message"]["content"].as_array()?.iter().find_map(|c| {
            (c["type"] == "tool_use").then(|| {
                let name = c["name"].as_str().unwrap_or("a tool");
                let short = name.rsplit("__").next().unwrap_or(name).trim_start_matches("windive_");
                match short {
                    "act" => {
                        let lines: Vec<&str> = c["input"]["lines"]
                            .as_array()
                            .map(|l| l.iter().filter_map(Value::as_str).collect())
                            .unwrap_or_default();
                        Event::Tool(format!("act: {}", lines.join("; ")))
                    }
                    "observe" => Event::Tool("looking at the screen".into()),
                    other => Event::Tool(other.to_string()),
                }
            })
        }),
        "result" => {
            let text = v["result"].as_str().unwrap_or_default().trim().to_string();
            if v["is_error"] == true {
                Some(Event::Failed(if text.is_empty() {
                    "Claude Code could not finish that".into()
                } else {
                    text
                }))
            } else {
                Some(Event::Reply(text))
            }
        }
        _ => None,
    }
}

pub type OnEvent = Arc<dyn Fn(Event) + Send + Sync>;

/// A running Claude Code for one hands-free session.
pub struct Claude {
    exe: PathBuf,
    config: PathBuf,
    workdir: PathBuf,
    model: Option<String>,
    on: OnEvent,
    session: Arc<Mutex<Option<String>>>,
    run: Option<(Child, ChildStdin)>,
}

impl Claude {
    /// Ready to start Claude Code at the first request. `workdir` holds its
    /// MCP config and is where it runs (no project files there).
    pub fn new(
        exe: PathBuf,
        python: &Path,
        port: u16,
        workdir: PathBuf,
        model: Option<String>,
        on: OnEvent,
    ) -> Result<Claude, String> {
        std::fs::create_dir_all(&workdir).map_err(|e| format!("cannot make {}: {e}", workdir.display()))?;
        let config = workdir.join("windive-mcp.json");
        std::fs::write(&config, mcp_config(python, port).to_string())
            .map_err(|e| format!("cannot write {}: {e}", config.display()))?;
        Ok(Claude {
            exe,
            config,
            workdir,
            model,
            on,
            session: Arc::new(Mutex::new(None)),
            run: None,
        })
    }

    fn start(&mut self) -> Result<(), String> {
        let resume = self.session.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let mut cmd = Command::new(&self.exe);
        cmd.args(args(&self.config, self.model.as_deref(), resume.as_deref()))
            .current_dir(&self.workdir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn().map_err(|e| format!("cannot start Claude Code: {e}"))?;
        let stdin = child.stdin.take().ok_or("Claude Code has no input")?;
        let stdout = child.stdout.take().ok_or("Claude Code has no output")?;
        let on = self.on.clone();
        let session = self.session.clone();
        std::thread::Builder::new()
            .name("windive-claude".into())
            .spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    let Ok(line) = line else { break };
                    match parse(&line) {
                        Some(Event::Ready(id)) => {
                            *session.lock().unwrap_or_else(|e| e.into_inner()) = Some(id);
                        }
                        Some(e) => on(e),
                        None => {}
                    }
                }
            })
            .map_err(|e| format!("cannot read Claude Code: {e}"))?;
        self.run = Some((child, stdin));
        Ok(())
    }

    /// Hand Claude Code what the person asked. Starts (or resumes) it when
    /// it is not running.
    pub fn ask(&mut self, text: &str) -> Result<(), String> {
        if let Some((child, _)) = &mut self.run
            && child.try_wait().ok().flatten().is_some()
        {
            self.run = None;
        }
        if self.run.is_none() {
            self.start()?;
        }
        let (_, stdin) = self.run.as_mut().unwrap();
        writeln!(stdin, "{}", user_line(text))
            .and_then(|()| stdin.flush())
            .map_err(|e| format!("cannot reach Claude Code: {e}"))
    }

    /// The person said stop: end Claude Code's turn now (its MCP server
    /// with it). The next request resumes the same conversation.
    pub fn stop(&mut self) {
        if let Some((child, stdin)) = self.run.take() {
            drop(stdin);
            kill_tree(child);
        }
    }
}

impl Drop for Claude {
    fn drop(&mut self) {
        self.stop();
    }
}

/// End a process and everything it started (npm's claude.cmd runs node,
/// which runs the MCP server's Python).
fn kill_tree(mut child: Child) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = Command::new("taskkill")
            .args(["/PID", &child.id().to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_code_gets_only_windives_tools_and_resumes_its_conversation() {
        let a = args(Path::new("C:/x/windive-mcp.json"), Some("sonnet"), Some("abc"));
        let at = |flag: &str| a.iter().position(|x| x == flag).map(|i| a[i + 1].as_str());
        assert_eq!(at("--tools"), Some(""), "no shell, no file edits");
        assert_eq!(at("--allowedTools"), Some(TOOLS.join(",").as_str()));
        assert!(a.contains(&"--strict-mcp-config".to_string()));
        assert_eq!(at("--mcp-config"), Some("C:/x/windive-mcp.json"));
        assert_eq!(at("--input-format"), Some("stream-json"));
        assert_eq!(at("--model"), Some("sonnet"));
        assert_eq!(at("--resume"), Some("abc"));
        let fresh = args(Path::new("c.json"), None, None);
        assert!(!fresh.contains(&"--resume".to_string()) && !fresh.contains(&"--model".to_string()));
        let cfg = mcp_config(Path::new("C:/py/python.exe"), 8765);
        assert_eq!(cfg["mcpServers"]["windive"]["env"]["WINDIVE_PORT"], "8765");
        assert_eq!(cfg["mcpServers"]["windive"]["args"][3], "windive.cli");
    }

    #[test]
    fn stream_json_lines_become_what_the_person_sees_and_hears() {
        let msg: Value = serde_json::from_str(&user_line("open \"Notepad\"")).unwrap();
        assert_eq!(msg["message"]["content"], "open \"Notepad\"");
        assert_eq!(
            parse(r#"{"type":"system","subtype":"init","session_id":"s1","tools":[]}"#),
            Some(Event::Ready("s1".into()))
        );
        let act = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"mcp__windive__windive_act","input":{"lines":["click 10 20","type \"hi\""]}}]}}"#;
        assert_eq!(parse(act), Some(Event::Tool("act: click 10 20; type \"hi\"".into())));
        let look = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Let me look"},{"type":"tool_use","name":"mcp__windive__windive_observe","input":{}}]}}"#;
        assert_eq!(parse(look), Some(Event::Tool("looking at the screen".into())));
        assert_eq!(
            parse(r#"{"type":"result","subtype":"success","is_error":false,"result":" Settings is open. "}"#),
            Some(Event::Reply("Settings is open.".into()))
        );
        assert_eq!(
            parse(r#"{"type":"result","is_error":true,"result":""}"#),
            Some(Event::Failed("Claude Code could not finish that".into()))
        );
        assert_eq!(parse(r#"{"type":"rate_limit_event"}"#), None);
        assert_eq!(parse("not json"), None);
    }
}
