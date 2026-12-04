//! Global hotkeys. Esc is claimed only while a session exists, and Return
//! only while an approval card is on screen.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

use super::app;
use super::log::log;
use crate::core::session::{Input, UserEvent};

pub struct Hotkeys {
    manager: Option<GlobalHotKeyManager>,
    activate: HotKey,
    activate_id: Arc<AtomicU32>,
    type_key: Option<HotKey>,
    type_id: Arc<AtomicU32>,
    escape: HotKey,
    escape_registered: bool,
    accept: HotKey,
    accept_registered: bool,
}

impl Hotkeys {
    pub fn new(activate: HotKey) -> Self {
        let escape = HotKey::new(None, Code::Escape);
        let accept = HotKey::new(None, Code::Enter);
        let manager = GlobalHotKeyManager::new()
            .map_err(|e| log!("hotkeys are unavailable: {e}"))
            .ok();
        if let Some(manager) = &manager
            && let Err(e) = manager.register(activate)
        {
            log!("could not register the activation hotkey {activate}: {e}");
        }
        let type_key = shift_variant(activate);
        if let (Some(manager), Some(tk)) = (&manager, type_key)
            && let Err(e) = manager.register(tk)
        {
            log!("could not register the type-prompt hotkey {tk}: {e}");
        }
        let activate_id = Arc::new(AtomicU32::new(activate.id()));
        let type_id = Arc::new(AtomicU32::new(type_key.map_or(0, |k| k.id())));
        let (escape_id, accept_id) = (escape.id(), accept.id());
        let act_ref = activate_id.clone();
        let type_ref = type_id.clone();
        // The handler replaces polling, so the run loop can sleep while idle.
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if event.state != HotKeyState::Pressed {
                return;
            }
            if event.id == act_ref.load(Ordering::Relaxed) {
                app::post(Input::User(UserEvent::Hotkey));
            } else if event.id != 0 && event.id == type_ref.load(Ordering::Relaxed) {
                app::on_main(|app| app.open_type_prompt());
            } else if event.id == escape_id {
                app::post(Input::User(UserEvent::Escape));
            } else if event.id == accept_id {
                app::on_main(|app| app.accept_card(true));
            }
        }));
        Self {
            manager,
            activate,
            activate_id,
            type_key,
            type_id,
            escape,
            escape_registered: false,
            accept,
            accept_registered: false,
        }
    }

    /// Replaces the activation hotkey (and its Shift+ type-prompt companion)
    /// live without restarting winny.
    pub fn set_activation(&mut self, next: HotKey) {
        if next == self.activate {
            return;
        }
        if let Some(manager) = &self.manager {
            let _ = manager.unregister(self.activate);
            if let Some(old_type) = self.type_key.take() {
                let _ = manager.unregister(old_type);
            }
            if let Err(e) = manager.register(next) {
                log!("could not register the activation hotkey {next}: {e}");
            }
            let next_type = shift_variant(next);
            if let Some(tk) = next_type
                && let Err(e) = manager.register(tk)
            {
                log!("could not register the type-prompt hotkey {tk}: {e}");
            }
            self.type_key = next_type;
            self.type_id
                .store(next_type.map_or(0, |k| k.id()), Ordering::Relaxed);
        }
        self.activate = next;
        self.activate_id.store(next.id(), Ordering::Relaxed);
    }

    pub fn claim_escape(&mut self, claim: bool) {
        claim_key(
            self.manager.as_ref(),
            self.escape,
            &mut self.escape_registered,
            claim,
            "Esc",
        );
    }

    /// Return accepts the card on screen. It is held only that long, so it
    /// never swallows Return typed into another app otherwise.
    pub fn claim_return(&mut self, claim: bool) {
        claim_key(
            self.manager.as_ref(),
            self.accept,
            &mut self.accept_registered,
            claim,
            "Return",
        );
    }
}

/// Adds `Shift` to the activation hotkey (e.g. `option+a` -> `option+shift+a`)
/// for keyboard text input, unless the activation hotkey already uses `Shift`.
fn shift_variant(base: HotKey) -> Option<HotKey> {
    if base.mods.contains(Modifiers::SHIFT) {
        return None;
    }
    Some(HotKey::new(Some(base.mods | Modifiers::SHIFT), base.key))
}

fn claim_key(
    manager: Option<&GlobalHotKeyManager>,
    key: HotKey,
    registered: &mut bool,
    claim: bool,
    name: &str,
) {
    let Some(manager) = manager else {
        return;
    };
    if claim == *registered {
        return;
    }
    let outcome = if claim {
        manager.register(key)
    } else {
        manager.unregister(key)
    };
    match outcome {
        Ok(()) => *registered = claim,
        Err(e) => log!(
            "could not {} {name}: {e}",
            if claim { "claim" } else { "release" }
        ),
    }
}
