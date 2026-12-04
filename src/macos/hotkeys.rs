//! Global hotkeys. Esc is claimed only while a session exists.

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

use super::app;
use super::log::log;
use crate::core::session::{Input, UserEvent};

pub struct Hotkeys {
    manager: Option<GlobalHotKeyManager>,
    escape: HotKey,
    escape_registered: bool,
}

impl Hotkeys {
    pub fn new(activate: HotKey) -> Self {
        let escape = HotKey::new(None, Code::Escape);
        let manager = GlobalHotKeyManager::new()
            .map_err(|e| log!("hotkeys are unavailable: {e}"))
            .ok();
        if let Some(manager) = &manager
            && let Err(e) = manager.register(activate)
        {
            log!("could not register the activation hotkey {activate}: {e}");
        }
        let (activate_id, escape_id) = (activate.id(), escape.id());
        // The handler replaces polling, so the run loop can sleep while idle.
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if event.state != HotKeyState::Pressed {
                return;
            }
            if event.id == activate_id {
                app::post(Input::User(UserEvent::Hotkey));
            } else if event.id == escape_id {
                app::post(Input::User(UserEvent::Escape));
            }
        }));
        Self {
            manager,
            escape,
            escape_registered: false,
        }
    }

    pub fn default_activation() -> HotKey {
        HotKey::new(Some(Modifiers::ALT), Code::KeyA)
    }

    pub fn claim_escape(&mut self, claim: bool) {
        let Some(manager) = &self.manager else {
            return;
        };
        if claim == self.escape_registered {
            return;
        }
        let outcome = if claim {
            manager.register(self.escape)
        } else {
            manager.unregister(self.escape)
        };
        match outcome {
            Ok(()) => self.escape_registered = claim,
            Err(e) => log!(
                "could not {} Esc: {e}",
                if claim { "claim" } else { "release" }
            ),
        }
    }
}
