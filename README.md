# winny

A voice assistant for macOS 26 or later. See the [wiki](https://github.com/DevYatsu/winny/wiki) for the specification.

## Build and run

```sh
./scripts/bundle.sh
open target/winny.app
```

winny runs as a background agent. It has no Dock icon and no Cmd+Tab entry.

## Quit

winny has no menu bar item. Quit it from a terminal:

```sh
pkill -x winny
```

## Signing and permissions

The script signs ad hoc by default. To use a signing identity:

```sh
CODESIGN_IDENTITY="Apple Development: You (TEAMID)" ./scripts/bundle.sh
```

The bundle identifier is always `com.devyatsu.winny`.

An ad-hoc signature changes whenever the binary changes. macOS may then ask for Microphone, Speech Recognition, Accessibility and Automation access again after a rebuild. Signing with a stable identity is the way to keep grants across rebuilds. To reset stale grants, run `tccutil reset All com.devyatsu.winny`.

## Use

Press Option+A to start. Press it again to send. Esc cancels or closes.

## Logs

winny logs to `~/Library/Logs/winny.log`.

## Configuration

Settings live in `~/.config/winny/config.toml`. winny writes this sample there if the file is missing:

```toml
# winny settings. Every key is optional.

# "responses" for the Responses API, "openai" for OpenAI-compatible chat
# completions, or "anthropic".
provider = "responses"

# The endpoint and model need tool support. The recommended setup is DeepSeek
# through Mistral. After changing provider, remove endpoint and model to get
# that provider's defaults.
endpoint = "https://api.mistral.ai/v1"
model = "deepseek-v4-1-flash-1017"

# The API key is not kept here. Store it in the macOS Keychain with:
#   winny.app/Contents/MacOS/winny set-key
# A local server that needs no key works without one.

# Speech language, such as "fr-FR". The default is the system language. It must
# support on-device recognition on this Mac, and the model must understand it.
# language = "en-US"

# Needs at least one of option, command, control or shift. Restart winny after
# changing it.
hotkey = "option+a"
```

- winny reads the file at every activation. Only a hotkey change needs a restart.
- An unknown key or invalid value shows an error that names the key.
- The speech language must support on-device recognition on your Mac. The chosen model must also handle that language.
- With a remote endpoint, the text of your request leaves your Mac. Clipboard text, selected text and command output leave it too when a request involves them.

### Speech language

winny recognizes one language per recording. It cannot detect which language you are speaking. Pick it in the settings window, which lists the languages your Mac can recognize on the device. Add more under System Settings, Keyboard, Dictation. The model answers in the language it receives.

### First launch

While no API key is stored for a remote endpoint, winny opens a setup window when it starts.

### Settings window

Press the hotkey and say "settings" ("paramètres", "Einstellungen", "ajustes", and so on). winny opens a window for the provider, endpoint, model, API key, speech language and hotkey. Saving keeps the comments in your config file.

### API key

The key lives in the macOS Keychain, filed under the endpoint's host. Store it once:

```sh
target/winny.app/Contents/MacOS/winny set-key
```

- The command reads the key without echoing it.
- If you put `api_key = "..."` in the config file, winny moves it to the Keychain the next time it reads the file, and removes the line.
- An ad-hoc signature changes with every build, so macOS may ask you to allow access again after a rebuild. A stable `CODESIGN_IDENTITY` avoids that.

### Mistral

The default provider is the Responses API on Mistral. The app does not read the repository `.env`: store your key with `set-key`.

### Anthropic

For Anthropic, set `provider = "anthropic"`, store your Anthropic key with `set-key`, and remove `endpoint` and `model`. winny then uses `https://api.anthropic.com/v1` and `claude-opus-5-5`. With that endpoint and a model that supports it, winny asks for server-side fallback (beta): if the model declines a request, Anthropic retries it on another Claude model.
