//! Global hotkeys. Esc is claimed only while a session exists, and Return
//! only while an approval card is on screen.

use global_hotkey::hotkey::{Code, HotKey};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

use super::app;
use super::log::log;
use crate::core::session::{Input, UserEvent};

pub struct Hotkeys {
    manager: Option<GlobalHotKeyManager>,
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
        let (activate_id, escape_id, accept_id) = (activate.id(), escape.id(), accept.id());
        // The handler replaces polling, so the run loop can sleep while idle.
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if event.state != HotKeyState::Pressed {
                return;
            }
            if event.id == activate_id {
                app::post(Input::User(UserEvent::Hotkey));
            } else if event.id == escape_id {
                app::post(Input::User(UserEvent::Escape));
            } else if event.id == accept_id {
                app::on_main(|app| app.accept_card(true));
            }
        }));
        Self {
            manager,
            escape,
            escape_registered: false,
            accept,
            accept_registered: false,
        }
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
