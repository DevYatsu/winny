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

Create `~/.config/voice-assistant/config.toml`. winny reads it at the start of every request.

```toml
# winny settings.

# Any OpenAI-compatible endpoint with tool support. The recommended setup is
# DeepSeek through OpenRouter. A local server works too.
endpoint = "https://openrouter.ai/api/v1"
model = "deepseek/deepseek-v4.1-flash"

# Leave empty for a local server that needs no key.
api_key = ""
```

With this setup, the text of your request goes to OpenRouter and then to the model provider. Restrict the file with `chmod 600`.
