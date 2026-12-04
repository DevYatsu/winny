# Manual verification

Checks that need a human on a real Mac. Close each issue once its boxes pass. Build with `./scripts/bundle.sh` and follow `~/Library/Logs/winny.log`. Spike checks (#2, #3) are in [spikes.md](spikes.md).

## #5 Live microphone level

- [ ] The first Option+A shows the microphone permission prompt.
- [ ] The arcs follow speech volume and rest during silence.
- [ ] Esc turns the macOS microphone indicator off.
- [ ] A denied permission shows an error and returns to Idle.
- [ ] Reduce Motion shows the calmer indicator.
