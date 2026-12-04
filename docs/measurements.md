# Measurements

Machine: Apple M3, macOS 26.5.2. Release build, ad-hoc signed bundle.

## Baseline with the hidden HUD (issue #4, 2026-12-04)

| Measure | Value | Command |
|---|---|---|
| Resident memory before the first activation | 8513 KB | `footprint -p $(pgrep -x winny)` |
| CPU time, 5 s after launch | 0.08 s | `ps -o time= -p <pid>` |
| CPU time, 65 s after launch | 0.09 s | same |

8513 KB is the baseline for the 10 MB budget.

## Release profile and TLS provider (issue #16, 2026-12-04)

Footprint is read 6 s after launch, before any activation.

| Build | Binary size | Footprint |
|---|---|---|
| Cargo release defaults | 6,666,544 B | 8257 KB |
| fat LTO, 1 codegen unit, stripped | 4,365,984 B | 8321 KB |
| same, `opt-level = "s"` | 2,963,696 B | 8289 KB |
| fat LTO build with `ring` instead of `aws-lc-rs` | 2,944,144 B | 8113 KB |

- **Profile:** fat LTO, 1 codegen unit, stripped, `opt-level = "s"`.
- **TLS provider:** `aws-lc-rs`, the `reqwest` default. At the same profile, `ring` saves 1.4 MB of binary and about 200 KB of memory. `rustls` marks its `ring` provider deprecated because it lacks post-quantum key exchange. The saving does not change whether any target is met.
- Neither comparison covers memory after a TLS connection.

## Panels (`cargo run --release --example measure_ui`)

The example shows each panel on screen. It loads no audio, speech or networking. Two runs agree within 1 MB.

| Stage | Footprint |
|---|---|
| Before any panel | 8.1 MB |
| HUD | 10 MB |
| HUD and answer bubble | 13 MB |
| HUD and approval card | 70 MB |
| Hidden again | 18 MB |
| After ten more cycles, hidden | 18–19 MB |

## Targets

| Target | Result |
|---|---|
| Under 10 MB before the first activation | Met: about 8 MB. |
| Under 10 MB after use | **Missed:** 18–19 MB from the panels alone. Speech and audio add to this. |
| Under 10 MB while a card is shown | **Missed:** 70 MB. |

Proposed revised targets, not yet accepted in the spec: under 10 MB before the first activation, and under 40 MB idle after ten real sessions. AppKit keeps its rendering caches after the first panel. The 40 MB figure is a guess until the ten-session measurement exists.

## Ten minutes of idle (issue #16, 2026-12-04)

The release binary ran alone, with a hotkey nobody presses and its own home folder. `top` and `footprint` were read 10 s after launch and 10 minutes later.

| Measure | After 10 s | After 10 min 10 s |
|---|---|---|
| CPU time | 0.06 s | 0.21 s |
| Idle wakeups (`top` IDLEW) | 0 | 0 |
| Context switches | 618 | 3407 |
| Footprint | 8641 KB | 8433 KB |

CPU time grows by 0.15 s in 600 s, or 0.025 %. **The 0 % idle CPU target is met to the precision `top` shows.** The context switches average 4.6 per second. Their source is not identified.

An earlier run is not an idle measurement: the hotkey was pressed about a dozen times during it. Its footprint rose from 8161 KB to 17 MB, which hints at the cost after real sessions. That build was older.

## Real use (issue #16, 2026-12-04)

Read from `~/Library/Logs/winny.log` and `footprint` while the developer used a `cargo run` debug build, about 20 activations in the log.

- **First response, 15 samples:** 435 to 4643 ms, median 769 ms. Add 750 ms of silence. 13 of 15 meet the 3 s target.
- **Footprint:** 36 MB. This is a debug build, so it does not replace the ten-session measurement of the release bundle.

## Limits and latency

- **Maximum recording length:** 60 s. Speech still running then is sent as it stands.
- **Network timeout:** 120 s per model request, raised from 60 s so that a model can write a custom window's page in one reply.
- **Latency target:** the first action or answer within 3 s of the end of speech. 0.75 s of that is the silence that ends a recording. winny logs `first response after N ms`; add 750 ms to N.

## Still to measure by hand

- [ ] `footprint -p $(pgrep -x winny)` after ten real sessions.
- [ ] N from ten sessions, read from `~/Library/Logs/winny.log`.
- [ ] Whether 750 ms of silence cuts you off in the middle of a sentence.
- [ ] Accept or reject the revised memory targets, and update the wiki.
