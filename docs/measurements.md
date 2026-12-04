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

## Limits and latency

- **Maximum recording length:** 60 s. Speech still running then is sent as it stands.
- **Network timeout:** 60 s per model request.
- **Latency target:** the first action or answer within 3 s of the end of speech. 0.75 s of that is the silence that ends a recording. winny logs `first response after N ms`; add 750 ms to N.

## Still to measure by hand

- [ ] `footprint -p $(pgrep -x winny)` after ten real sessions.
- [ ] N from ten sessions, read from `~/Library/Logs/winny.log`.
- [ ] Whether 750 ms of silence cuts you off in the middle of a sentence.
- [ ] Accept or reject the revised memory targets, and update the wiki.
