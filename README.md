# WinDive

<p>
  <a href="https://github.com/rohitmarmit/windive/actions/workflows/ci.yml"><img src="https://github.com/rohitmarmit/windive/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="License: MIT"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4?logo=windows" alt="Windows 10 and 11">
</p>

**Talk to your Windows PC, and it does the work.**

> **WinDive is a Windows version built from the [Freefall](https://github.com/walidboulanouar/freefall) project**, an open-source (MIT) voice and screen agent for macOS. Full credit to Freefall and its contributors. See [Credits](#credits).

WinDive is a free, open-source assistant that can use your computer for you. You tell it what you want, by typing or by speaking, for example:

> "WinDive, open Calculator and work out 18 percent of 2,450."

WinDive looks at your screen, decides what to click and type, shows you where it is about to act, and then does it, one step at a time. It asks you first before anything risky, and it stops the moment you touch the mouse.

---

## Contents

1. [What you need](#1-what-you-need)
2. [Install WinDive (one time)](#2-install-windive-one-time)
3. [Start WinDive](#3-start-windive)
4. [Set it up the first time](#4-set-it-up-the-first-time)
5. [Ask WinDive to do something](#5-ask-windive-to-do-something)
6. [Choose a brain](#6-choose-a-brain)
7. [Modes: how much WinDive is allowed to do](#7-modes-how-much-windive-is-allowed-to-do)
8. [Staying safe and in control](#8-staying-safe-and-in-control)
9. [Let Claude Code drive your PC (for developers)](#9-let-claude-code-drive-your-pc-for-developers)
10. [Troubleshooting](#10-troubleshooting)
11. [Update or uninstall](#11-update-or-uninstall)
12. [Privacy](#12-privacy)
13. [For developers](#13-for-developers)
14. [Credits](#credits)

---

## 1. What you need

- A PC with **Windows 10 or Windows 11** (64-bit).
- About **5 GB of free disk space** (the build tools, plus about 700 MB for the speech model).
- A **microphone** if you want to talk to it. Typing works without one.
- **One "brain"** (the AI that decides what to do). Pick any one; you can change it later:
  - **Claude Code**, if you have a Claude subscription. No API key needed.
  - **Gemini Live**, which needs a Google Gemini API key (there is a free tier).
  - **An API key** from OpenAI, Anthropic, Google Gemini or OpenRouter.
  - **A free model on your own PC** with [Ollama](https://ollama.com) or [LM Studio](https://lmstudio.ai). Nothing leaves your PC, but it needs a fairly powerful computer.
  - Or just try **Demo**, which needs nothing and shows how WinDive works.

There is no ready-made installer to download yet, so for now you build WinDive yourself. It takes about 20 minutes, mostly waiting for downloads, and you only do it once. Follow the steps exactly and you'll be fine.

## 2. Install WinDive (one time)

### Step 1: Install the tools WinDive is built with

Install these four free programs, in this order. Keep the default options unless the step says otherwise.

1. **Git**: download it from [git-scm.com/download/win](https://git-scm.com/download/win) and install it.
2. **Python 3.12**: download it from [python.org/downloads/windows](https://www.python.org/downloads/windows/). On the first installer screen, tick **"Add python.exe to PATH"**, then click **Install Now**.
3. **Visual Studio Build Tools**: download them from [visualstudio.microsoft.com/visual-cpp-build-tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/). In the installer, tick **"Desktop development with C++"**, then click **Install**. This one is large; let it finish.
4. **Rust**: download `rustup-init.exe` from [rustup.rs](https://rustup.rs), run it, and press **Enter** to accept the default install.

After installing all four, **restart your PC** so Windows picks them up.

### Step 2: Download WinDive and build it

1. Open **PowerShell**: press the **Windows key**, type `PowerShell`, and press **Enter**.
2. Copy and paste these commands one block at a time, pressing **Enter** after each one.

Download WinDive into `C:\windive`. A short folder path avoids a known Windows build problem with long paths.

```powershell
git clone https://github.com/rohitmarmit/windive C:\windive
cd C:\windive
```

Install WinDive's brain (its Python part). This downloads a few hundred MB:

```powershell
py -3.12 -m venv .venv
.venv\Scripts\python.exe -m pip install -e ".[voice,local-stt]"
```

Build the WinDive app. The first build takes 5–10 minutes:

```powershell
cargo build --release --locked --manifest-path clients\Cargo.toml -p windive-windows --bins
```

Tell WinDive where its brain is. You only do this once:

```powershell
setx WINDIVE_PYTHON "C:\windive\.venv\Scripts\python.exe"
```

WinDive is installed. Close PowerShell.

### Step 3: Make it easy to open (optional)

1. Open File Explorer and go to `C:\windive\clients\target\release`.
2. Right-click **windive-tray.exe** and choose **Show more options**, then **Send to**, then **Desktop (create shortcut)**.

To start WinDive whenever you sign in to Windows, press **Windows key + R**, type `shell:startup`, press **Enter**, and copy that shortcut into the folder that opens.

## 3. Start WinDive

Double-click **windive-tray.exe** (or your shortcut).

WinDive opens its window, and a WinDive icon appears in the **system tray**, the small icons next to the clock. If you close the window, WinDive keeps running there.

- **Open the window again:** click the tray icon, or press **Ctrl + Shift + Space** from anywhere.
- **Tray menu:** right-click the tray icon for **Settings…**, **Restart brain** and **Quit WinDive**.

## 4. Set it up the first time

Click **Settings…** in the WinDive window. You'll see these sections:

**Model that plans your requests**

Pick who does the thinking:
- **Demo (no key, nothing leaves this PC)**: try WinDive without an account. It shows the steps but isn't smart.
- **OpenAI**, **Anthropic**, **Google Gemini** or **OpenRouter**: paste your **API key** in the box below. The model name is filled in for you.
- **Ollama** or **LM Studio**: a model running on your own PC. Start Ollama or LM Studio first.

If you plan to use **Claude Code** as the brain (see [section 6](#6-choose-a-brain)), you can leave this on Demo.

**Voice: hold Ctrl+Space in any app, speak, let go**

Pick how WinDive turns your speech into text:
- **On this PC: Parakeet** (recommended): the fastest, and your voice never leaves your PC. Click **Download speech model** once (about 670 MB).
- **On this PC: Whisper small** or **Whisper turbo**: other on-device options.
- **OpenAI speech to text**: uses an OpenAI key.
- **Off: type requests only**.

Click **Save**.

Your API keys are stored safely in **Windows Credential Manager**, never in a plain file.

## 5. Ask WinDive to do something

First, in the main window, set **Mode** to **Drive: uses your mouse and keyboard (asks first)**. The first time, WinDive asks for permission to use your mouse and keyboard; click **Yes**. (Other modes are in [section 7](#7-modes-how-much-windive-is-allowed-to-do).)

Optionally, pick an **App** to limit WinDive to one window, or leave it on **Whole screen**. Click **Refresh** if the app you want isn't in the list.

Then ask in any of these three ways:

### Type it

Type your request in **"What should WinDive do?"** and click **Go** (or press **Enter**).

### Push to talk

Hold **Ctrl + Space** in any app, say what you want, and let go. WinDive starts as soon as you let go.

### Hands-free

1. Click **Hands-free**.
2. Say **"WinDive"**, then your request, for example: *"WinDive, open Notepad and write a shopping list for a pasta dinner."*
3. Keep talking normally. Pauses are fine.
4. Say **"Stop"** to stop a task, or **"thanks"** when you're done. After 30 seconds of quiet, say "WinDive" again to wake it.
5. Click **Stop** (or press **Esc** twice) to turn listening off.

### Good requests to try

- "Open Calculator and work out 18 percent of 2,450."
- "Open Notepad and write a short thank-you note to my team."
- "Open File Explorer and go to my Downloads folder."
- "Search the web for tomorrow's weather in London and tell me."
- "Where do I change my display resolution? Show me." (WinDive draws on the screen to point it out.)

**Tips**
- Say one task at a time, clearly.
- Name the app if you can: "In Edge, …" or "Open Paint and …".
- **Replies** sets how WinDive answers: **Speak and show text**, **Show text only**, **Speak only** or **No replies**.
- **Show WinDive's cursor** shows a pointer where WinDive is about to click.
- **Clear drawings** removes circles, arrows and labels WinDive drew on your screen.

## 6. Choose a brain

The **Brain** list in the main window decides who acts on hands-free requests.

| Brain | What it's like | What you need |
|---|---|---|
| **WinDive's planner** | Uses the model you picked in Settings | The key for that model (or Demo, Ollama, LM Studio) |
| **Claude Code** | Very capable. Uses your own Claude subscription. Pick **Opus** (smartest), **Sonnet** (balanced) or **Haiku** (fastest) in the list next to it. | [Claude Code](https://claude.com/claude-code) installed and signed in, plus a speech model (Parakeet) for voice |
| **Gemini Live** | Watches your screen as live video, hears you directly, and acts while you're still talking | A Google Gemini API key: choose Google Gemini in Settings once and paste the key |

**Setting up Claude Code:** install it from [claude.com/claude-code](https://claude.com/claude-code), open PowerShell, run `claude` once, and sign in. Then pick **Claude Code** as WinDive's brain. WinDive only lets Claude Code use WinDive's own screen tools: no shell commands and no file edits.

## 7. Modes: how much WinDive is allowed to do

| Mode | What happens |
|---|---|
| **Dry run** | Shows what it would do, and touches nothing. Good for a first try. |
| **Guide** | Explains and points things out on your screen, but never clicks or types. |
| **Background** | Works inside one app without moving your mouse pointer. |
| **Drive** | Uses your real mouse and keyboard, like a person would. Asks your permission first. |

## 8. Staying safe and in control

- **Touch the mouse or keyboard** and WinDive stops right away.
- **Press Esc twice**, or click **Stop**, to stop everything.
- **Every step is checked before it runs.** Safe steps (like pressing Tab) go straight through. Risky steps, such as closing an app, sending a message or paying for something, make WinDive **ask you first**: click **Yes** or **No**, or just say "yes" or "no" out loud. Dangerous steps are refused.
- **Before the first screenshot**, WinDive asks you whether it may share your screen with the model you chose.
- WinDive works only through what's on your screen, your mouse and your keyboard, and its safety check refuses dangerous commands.

Treat it like a helpful new assistant: watch what it does at first, and don't leave it working unattended in your email, banking or other important accounts.

## 9. Let Claude Code drive your PC (for developers)

Instead of WinDive's own brain, a Claude Code session can see and control your desktop through WinDive's tools (MCP).

1. Register WinDive with Claude Code once, in PowerShell:

   ```powershell
   claude mcp add windive -- C:\windive\.venv\Scripts\python.exe -I -B -m windive.cli mcp
   ```

2. In WinDive, pick a **Mode** (for example Drive) and click **Let an agent drive**.
3. In Claude Code, ask it to use WinDive, for example: *"Use WinDive to open Notepad and type a haiku."* It uses the tools `windive_observe`, `windive_act`, `windive_decide` and `windive_stop`, and every action still goes through WinDive's safety check.

## 10. Troubleshooting

| Problem | What to do |
|---|---|
| **"WinDive cannot find its brain"** | Run the `setx WINDIVE_PYTHON …` command from step 2 again, then fully quit WinDive (right-click the tray icon, **Quit WinDive**) and start it again. |
| **The build fails with a linker or `link.exe` error** | Visual Studio Build Tools are missing the C++ part. Run their installer again and tick **"Desktop development with C++"**. Keep WinDive in a short folder such as `C:\windive`. |
| **`py` or `cargo` is "not recognized"** | Restart your PC after installing Python and Rust. For Python, reinstall and tick **"Add python.exe to PATH"**. |
| **Ctrl + Shift + Space does nothing** | Another app uses that shortcut. Open WinDive from its tray icon instead. |
| **It doesn't react when I say "WinDive"** | Make sure **Hands-free** is on and a speech model is downloaded in Settings (Gemini Live doesn't need one). Say "WinDive" clearly at the start of the sentence. Check the microphone in Windows Settings > System > Sound. |
| **It hears me wrong** | Use **Parakeet** in Settings, speak a bit slower, and keep background noise down. |
| **"Choose a real model in Settings"** | Pick a provider and paste its key in Settings, or pick **Claude Code** as the brain. |
| **Claude Code doesn't respond** | Open PowerShell, run `claude`, and check that you're signed in. |
| **Gemini Live says it needs a key** | In Settings, pick **Google Gemini**, paste your Gemini API key, and click **Save**. |
| **It does something wrong** | Move the mouse to stop it, then ask again more specifically. |
| **Anything else** | Right-click the tray icon, choose **Restart brain**, and try again. The brain's log is in `%USERPROFILE%\.windive\brain.log`. Please [open an issue](https://github.com/rohitmarmit/windive/issues) with what happened. |

## 11. Update or uninstall

**Update to the latest version.** Quit WinDive (right-click the tray icon, **Quit WinDive**), then in PowerShell:

```powershell
cd C:\windive
git pull
.venv\Scripts\python.exe -m pip install -e ".[voice,local-stt]"
cargo build --release --locked --manifest-path clients\Cargo.toml -p windive-windows --bins
```

**Uninstall.** Quit WinDive, then:
1. Delete the `C:\windive` folder.
2. Delete the `.windive` folder in your user folder (`C:\Users\<you>\.windive`). It holds your settings and the speech model.
3. Optionally, remove saved keys: open **Credential Manager** from the Start menu, choose **Windows Credentials**, and remove the entries that start with **WinDive/**.
4. Remove any shortcuts you made.

## 12. Privacy

- Your screen and what you say go **only to the brain you choose**, and only while WinDive is working on a request.
- With **Parakeet** or **Whisper**, speech recognition happens on your PC.
- With **Ollama** or **LM Studio**, everything stays on your PC.
- WinDive has **no telemetry**: it doesn't track you or send usage data anywhere.
- API keys are kept in Windows Credential Manager.

## 13. For developers

**How it fits together**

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

**Run the tests**

```powershell
.venv\Scripts\python.exe -m pip install -e ".[dev]"
.venv\Scripts\python.exe -m pytest -p no:cacheprovider
$env:WINDIVE_PYTHON = "$PWD\.venv\Scripts\python.exe"
cargo test --locked --manifest-path clients\Cargo.toml --workspace
```

**Build an installer:** `clients\windows\packaging\build-msi.ps1` builds an MSI. It isn't code-signed yet, so Windows SmartScreen warns on first run.

Contributions are welcome: see [CONTRIBUTING.md](CONTRIBUTING.md). To report a security problem, see [SECURITY.md](SECURITY.md).

## Credits

WinDive is a Windows version built from the [Freefall](https://github.com/walidboulanouar/freefall) project (https://github.com/walidboulanouar/freefall). Freefall is made by its contributors and released under the MIT license. The brain, the protocol and the safety gate come from Freefall. WinDive adds the Windows app and its Windows-only features: hands-free voice, Claude Code and Gemini Live as brains, on-screen drawing, and Parakeet speech recognition. The original copyright notice is kept in [LICENSE](LICENSE).

## License

[MIT](LICENSE)
