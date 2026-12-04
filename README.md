# winny

A lightweight voice and text assistant for macOS 26+. Press `Option+A`, speak, and winny answers, controls your Mac, or builds mini-apps on the fly. See the [wiki](https://github.com/DevYatsu/winny/wiki) for the full specification.

## How it works

1. **Trigger** — Press `Option+A` and speak (or `Option+Shift+A` to type). Media pauses automatically while you talk.
2. **Transcribe on-device** — macOS converts speech to text locally; audio never leaves your Mac.
3. **Answer or act** — Your LLM streams a reply in a draggable floating bubble, executes safe actions directly, or shows an approval card (`Return` to run) for mutating shell commands and deletions.
4. **Follow up** — Keep speaking to continue the conversation, or press `Esc` to close.

Use the **waveform icon** in the menu bar to type a prompt, reopen recent replies, manage custom apps, open Settings, or quit.

## Examples

| Say or type | What happens |
|---|---|
| *"What's the difference between TCP and UDP?"* | Streams a concise answer with copyable code/values |
| *"Open Spotify"*, *"Open the Programming folder"* | Launches the app, website, or local file/folder |
| *"Volume to 30"*, *"Next song"*, *"Dark mode"* | Controls volume, media playback, screen lock, or appearance |
| *"Fix the grammar in my selected text"* | Reads and replaces your selection or clipboard |
| *"Find the largest files in Downloads"* | Runs read-only shell commands directly; asks approval for writes |
| *"Build me a Pomodoro timer"* | Creates a live, sandboxed mini-app window (see below) |
| *"Settings"* or *"Switch to French"* | Opens the settings window |

### Custom mini-apps

Describe a tool—a timer, checklist, scratchpad, or converter—and winny builds it as a live local window. Keep talking to refine it (*"make the buttons bigger"*, *"add a reset button"*). Apps persist in `~/.config/winny/windows/`, save their own local data, and have no network access.

## Install & setup

Requires a Rust toolchain and Xcode Command Line Tools.

```sh
./scripts/bundle.sh
open target/winny.app
```

1. On first launch, paste your API key (default: [Mistral](https://console.mistral.ai) with `deepseek-v4-1-flash-1017`), pick your speech language, and click **Save**.
2. Press `Option+A` and grant **Microphone** and **Speech Recognition** access.
   *(Optional: **Accessibility** for selected text, media keys, and lock; **Automation** for Spotify and dark mode.)*

## Shortcuts

| Shortcut | Action |
|---|---|
| `Option+A` | Start speaking, send early, or resume |
| `Option+Shift+A` | Open the keyboard prompt |
| `Return` | Approve a proposed command |
| `Esc` | Cancel or dismiss |

## Providers & configuration

Configure everything in **Settings** (or edit `~/.config/winny/config.toml`). API keys are stored in the macOS Keychain per endpoint host.

| Provider | Default endpoint | Default model |
|---|---|---|
| `responses` | `https://api.mistral.ai/v1` | `deepseek-v4-1-flash-1017` |
| `openai` | `https://openrouter.ai/api/v1` | `deepseek/deepseek-v4.1-flash` |
| `anthropic` | `https://api.anthropic.com/v1` | `claude-opus-5-5` |

Local OpenAI-compatible servers (e.g. `localhost`) work without an API key.

## Troubleshooting

- **Logs:** `~/Library/Logs/winny.log`
- **Repeated permission prompts after rebuild:** Sign with a stable identity: `CODESIGN_IDENTITY="Apple Development: You (TEAMID)" ./scripts/bundle.sh`
- **Reset permissions:** `tccutil reset All com.devyatsu.winny`
