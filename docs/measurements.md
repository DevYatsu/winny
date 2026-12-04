# Measurements

Machine: Apple M3, macOS 26.5.2. Release build, ad-hoc signed bundle.

## Baseline with the hidden HUD (issue #4, 2026-12-04)

| Measure | Value | Command |
|---|---|---|
| Resident memory before the first activation | 8513 KB | `footprint -p $(pgrep -x winny)` |
| CPU time, 5 s after launch | 0.08 s | `ps -o time= -p <pid>` |
| CPU time, 65 s after launch | 0.09 s | same |

8513 KB is the baseline for the 10 MB budget.
