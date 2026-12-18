# WinDive

<p>
  <a href="https://github.com/rohitmarmit/windive/actions/workflows/ci.yml"><img src="https://github.com/rohitmarmit/windive/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="License: MIT"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4?logo=windows" alt="Windows 10 and 11">
</p>

**Talk to your Windows PC, and it does the work.**

WinDive is an open-source voice and screen agent for Windows. Say what you want ("WinDive, open Notepad and write a shopping list") and it looks at your screen, moves the mouse, types and clicks until it is done. It shows you where it is about to act, and it asks before anything risky.

It works with the model you choose: Claude Code on your own Claude plan, Gemini Live, OpenAI, Anthropic, Google Gemini, OpenRouter, or a model on your own PC through Ollama or LM Studio.

> **WinDive is a Windows version built from the [Freefall](https://github.com/walidboulanouar/freefall) project**, an open-source (MIT) voice and screen agent for macOS. Full credit to Freefall and its contributors. See [Credits](#credits).

## What it can do

- **Hands-free voice.** Turn on Hands-free, say "WinDive" once, then talk normally. Pauses are fine. Say "Stop" to stop a task, or "thanks" when you are done.
- **Speech recognition on your PC.** Parakeet turns your speech into text in under half a second, and nothing leaves your PC. Whisper is also offered, or OpenAI's cloud speech to text.
- **Pick the brain:**
  - **Claude Code**: your own Claude subscription plans each step. No API key needed. Choose Opus, Sonnet or Haiku in the app.
  - **Gemini Live**: it watches your screen as live video, hears you directly and acts while you talk.
  - **WinDive's planner**: any model from OpenAI, Anthropic, Gemini, OpenRouter, Ollama or LM Studio.
- **Drive mode or Agent mode.** In Drive mode it uses your real mouse and keyboard. In Agent mode, another agent (Claude Code, through MCP) drives your PC with WinDive's tools.
- **A companion on screen.** A pointer shows where it is about to click. It can also draw on the screen (circles, arrows, labels) to point things out, and write its replies there.
- **Safety check on every step.** A safety gate reads each action before it runs. It lets safe navigation through at once, asks you about risky steps (closing apps, payments, sending messages), and blocks the dangerous ones. You can answer "yes" or "no" out loud.
- **You stay in control.** Touch the mouse or keyboard and WinDive stops. Esc twice stops everything.
- **Keys stay safe.** API keys are kept in Windows Credential Manager, never in a file.

## Install from source

You need Windows 10 or 11 (x64), [Rust](https://rustup.rs) (with the MSVC build tools) and Python 3.11 or later.

```powershell
git clone https://github.com/rohitmarmit/windive
cd windive

# The brain (Python)
py -3.12 -m venv .venv
.venv\Scripts\python.exe -m pip install -e ".[voice,local-stt]"

# The app (Rust)
cargo build --release --locked --manifest-path clients\Cargo.toml -p windive-windows --bins

# Run it: WinDive appears in the system tray
$env:WINDIVE_PYTHON = "$PWD\.venv\Scripts\python.exe"
.\clients\target\release\windive-tray.exe
```

To build an MSI installer, run `clients\windows\packaging\build-msi.ps1`. The installer is not code-signed yet, so Windows SmartScreen will warn on first run.

## First run

1. Open WinDive from the tray icon, or press **Ctrl+Shift+Space**.
2. In **Settings**:
   - **Model**: pick a provider and paste its key. Pick **Demo** to try it without a key.
   - **Speech to text**: pick **Parakeet** (downloaded once, about 670 MB).
   - **Brain**: Claude Code, Gemini Live or WinDive's planner.
3. Pick **Drive mode** and allow WinDive to use your mouse and keyboard.
4. Type a request and press Enter, hold **Ctrl+Space** to talk, or turn on **Hands-free** and say "WinDive".

Claude Code as the brain needs the [Claude Code CLI](https://claude.com/claude-code), signed in. Gemini Live needs a Gemini API key.

## How it works

```
 microphone ─► speech to text (Parakeet, on your PC)
                    │
 screen ─────► brain (Python, src/windive) ──► safety gate ──► Windows app (Rust)
                 planner: Claude Code / Gemini Live / any model     mouse, keyboard, overlay
```

- `clients/windows`: the tray app, screen capture, input, the overlay and Credential Manager (Rust).
- `clients/core`, `clients/protocol`: the session runner and the JSON protocol shared with the brain.
- `src/windive`: the brain: planners, speech, Gemini Live, the safety gate and the MCP server.
- `protocol/windive-protocol.v1.json`: the wire protocol between the app and the brain.

## Tests

```powershell
.venv\Scripts\python.exe -m pip install -e ".[dev]"
.venv\Scripts\python.exe -m pytest -p no:cacheprovider
$env:WINDIVE_PYTHON = "$PWD\.venv\Scripts\python.exe"
cargo test --locked --manifest-path clients\Cargo.toml --workspace
```

## Privacy

Screenshots and what you say go only to the model you pick. With Parakeet or Whisper, speech recognition runs on your PC. With Ollama or LM Studio, everything stays on your PC. WinDive has no telemetry.

## Credits

WinDive is a Windows version built from the [Freefall](https://github.com/walidboulanouar/freefall) project (https://github.com/walidboulanouar/freefall). Freefall is made by its contributors and released under the MIT license. The brain, the protocol and the safety gate come from Freefall. WinDive adds the Windows app and its Windows-only features: hands-free voice, Claude Code and Gemini Live as brains, on-screen drawing, and Parakeet speech recognition. The original copyright notice is kept in [LICENSE](LICENSE).

## License

[MIT](LICENSE)
