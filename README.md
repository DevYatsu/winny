# winny

A voice assistant for macOS 26 or later. Press Option+A, speak, and winny answers or acts. See the [wiki](https://github.com/DevYatsu/winny/wiki) for the specification.

## Install

You need a Rust toolchain and Apple's command line tools.

```sh
./scripts/bundle.sh
open target/winny.app
```

winny runs in the background. It has no Dock icon, no Cmd+Tab entry and no menu bar item.

## Set up

1. On first start, winny opens a setup window.
2. Paste your API key. The default service is [Mistral](https://console.mistral.ai), with the model `deepseek-v4-1-flash-1017`.
3. Pick the language you speak, then click Save.
4. Press Option+A. macOS asks for Microphone and Speech Recognition access the first time.

## Use

| Action | How |
|---|---|
| Start speaking | Press Option+A |
| Send | Pause briefly, or press Option+A again |
| Reply | Just speak: winny listens again after each answer |
| Resume after a silence | Press Option+A while the answer is still shown |
| Cancel or close | Press Esc |
| Open settings | Say "settings", "paramètres", "Einstellungen", "ajustes", and so on |
| Quit | Run `pkill -x winny` in a terminal |

winny's model shapes each answer: a title, a success or warning mark, a narrow or wide panel, and the buttons that suit it.

| Button | What it does |
|---|---|
| Copy | Copies the whole answer |
| Copy code | Sits under one code block and copies only that |
| Copy … | Copies a value shown in the answer |
| Open … | Opens a link shown in the answer |
| Search “…” | Searches the web for exactly what the button says |
| A suggested answer | Says exactly what the button says |
| Read aloud | Speaks the answer, with the microphone closed |
| Close | Always there |

The model cannot add a button that runs a command or approves one.

A conversation continues until winny judges it finished, for example when you say goodbye or after a simple action. The microphone is open only while winny shows that it is listening. Whatever it hears then is sent to the model.

You can ask a question, open a website, work with your clipboard or selected text, control Spotify, or have winny propose shell commands. Every command waits for your approval and shows its exact text first. Selected text needs Accessibility access. Spotify needs Automation access.

## Settings

Change everything in the settings window. You do not need to edit any file.

| Setting | Meaning |
|---|---|
| Provider | `responses` (the Responses API, used by Mistral), `openai` (OpenAI-compatible chat completions) or `anthropic` |
| Endpoint, Model | Leave empty to use the provider's defaults. The model must support tools. |
| API key | Stored in the macOS Keychain, one per endpoint host. Leave empty to keep the stored one. |
| Language | The language you speak |
| Hotkey | Needs Option, Command, Control or Shift. Applies after a restart. |

### Languages

winny recognizes one language per recording. It cannot detect which language you are speaking. The settings window lists the languages your Mac can recognize on the device. To add one, add it under System Settings, Keyboard, Dictation.

### Other services

| Provider | Default endpoint | Default model |
|---|---|---|
| `responses` | `https://api.mistral.ai/v1` | `deepseek-v4-1-flash-1017` |
| `openai` | `https://openrouter.ai/api/v1` | `deepseek/deepseek-v4.1-flash` |
| `anthropic` | `https://api.anthropic.com/v1` | `claude-opus-5-5` |

A local server works too, without a key. With the official Anthropic endpoint and a model that supports it, winny asks for server-side fallback (beta): if the model declines a request, Anthropic retries it on another Claude model.

## Continuous integration and releases

- **CI** (`.github/workflows/ci.yml`) runs on pull requests and on `master`: format check, lints, tests, a dependency audit, and a bundle build that it verifies and uploads.
- **Releases** (`.github/workflows/release.yml`) run on a `v*` tag that matches the version in `Cargo.toml`. The workflow tests, builds, and publishes a zip with its SHA-256 checksum.
- Without secrets, a release is ad-hoc signed, and macOS warns people who download it. To sign and notarize, add the repository secrets `MACOS_CERTIFICATE` (base64 of a Developer ID `.p12`), `MACOS_CERTIFICATE_PASSWORD`, `CODESIGN_IDENTITY`, `APPLE_ID`, `APPLE_TEAM_ID` and `APPLE_APP_PASSWORD` (an app-specific password).

## Privacy

- Speech is recognized on your Mac. Audio never leaves it.
- With a remote endpoint, the text of your request is sent to it. Clipboard text, selected text and command output are sent too when a request involves them.
- The API key is kept in the Keychain, not in a file.

## Troubleshooting

- **Logs:** `~/Library/Logs/winny.log`.
- **macOS asks for access again after a rebuild:** the default ad-hoc signature changes with each build. This covers Microphone, Speech Recognition, Accessibility, Automation and the Keychain. Sign with a stable identity to avoid it:

  ```sh
  CODESIGN_IDENTITY="Apple Development: You (TEAMID)" ./scripts/bundle.sh
  ```

- **Stale permissions:** `tccutil reset All com.devyatsu.winny`.

## For advanced use

The settings window saves to `~/.config/winny/config.toml`. You can edit it by hand: winny reads it at every activation, and an invalid value shows an error that names the key. You can also store a key from a terminal with `target/winny.app/Contents/MacOS/winny set-key`. A key written into the file is moved to the Keychain.
