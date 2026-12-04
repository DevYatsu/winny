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
