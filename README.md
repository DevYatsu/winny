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

# Leave empty for a local server that needs no key.
api_key = ""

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
- winny logs a warning if other users can read a file that holds a key. Restrict it with `chmod 600`.

### Mistral

The default provider is the Responses API on Mistral. The app does not read the repository `.env`: put your key in `api_key` in the config file.

### Anthropic

For Anthropic, set `provider = "anthropic"`, your Anthropic `api_key`, and remove `endpoint` and `model`. winny then uses `https://api.anthropic.com/v1` and `claude-opus-5-5`. With that endpoint and a model that supports it, winny asks for server-side fallback (beta): if the model declines a request, Anthropic retries it on another Claude model.
