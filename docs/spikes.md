# Spike results

## Focus (issue #2)

**Chosen method:** a borderless, non-activating `NSPanel` subclass created through `objc2-app-kit` (`src/macos/panel.rs`).

- The subclass returns `false` from `canBecomeKeyWindow` and `canBecomeMainWindow`.
- winny shows it with `orderFrontRegardless`, never `makeKeyAndOrderFront`.
- `NSStatusWindowLevel` with `CanJoinAllSpaces | FullScreenAuxiliary` keeps it above full-screen apps on every Space.
- Buttons return `true` from `acceptsFirstMouse:`, so the first click counts.
- `global-hotkey` 0.11.0 runs on the plain `NSApplication` run loop through its event handler, without polling.

**winit:** macOS does not need it. winny uses `NSApplication` directly.

**Observed automatically** (`cargo run --example spike_focus`, 2026-12-04, macOS 26.5.2): across a show and a hide, the panel never became key and the frontmost app stayed unchanged.

**Needs a human:**

- [ ] Type in another app while the panel shows and hides. No keystroke is lost.
- [ ] A text selection in the other app stays active.
- [ ] The panel stays above a full-screen app and follows the active Space.
- [ ] Clicking **Test** prints `click #1` with `panel_is_key=false`, and the selection stays.
- [ ] Option+A prints `hotkey received`.
