use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, Ordering};

use super::*;
use crate::core::tool::Status;

#[derive(Default)]
struct Clipboard {
    text: Mutex<Option<String>>,
    revision: AtomicI64,
}

impl TextClipboard for Clipboard {
    fn read(&self) -> Result<Option<String>, String> {
        Ok(self.text.lock().unwrap().clone())
    }
    fn write(&self, text: &str) -> Result<(), String> {
        *self.text.lock().unwrap() = Some(text.into());
        self.revision.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn clear(&self) -> Result<(), String> {
        *self.text.lock().unwrap() = None;
        Ok(())
    }
}

struct Fake {
    clipboard: Arc<Clipboard>,
    selected: Mutex<Option<String>>,
    pasted: Mutex<Option<String>>,
    front: AtomicI32,
    allowed: AtomicBool,
}

impl Desktop for Fake {
    fn can_send_keys(&self) -> bool {
        self.allowed.load(Ordering::SeqCst)
    }
    fn frontmost_app(&self) -> Option<i32> {
        Some(self.front.load(Ordering::SeqCst))
    }
    fn clipboard_revision(&self) -> i64 {
        self.clipboard.revision.load(Ordering::SeqCst)
    }
    fn send_copy(&self) -> Result<(), String> {
        if let Some(text) = self.selected.lock().unwrap().as_deref() {
            self.clipboard.write(text)?;
        }
        Ok(())
    }
    fn send_paste(&self) -> Result<(), String> {
        *self.pasted.lock().unwrap() = self.clipboard.read()?;
        Ok(())
    }
}

fn setup(selected: Option<&str>) -> (Arc<Fake>, Arc<Selection>) {
    let clipboard = Arc::new(Clipboard::default());
    clipboard.write("old").unwrap();
    let desktop = Arc::new(Fake {
        clipboard: clipboard.clone(),
        selected: Mutex::new(selected.map(str::to_owned)),
        pasted: Mutex::default(),
        front: AtomicI32::new(1),
        allowed: AtomicBool::new(true),
    });
    (desktop.clone(), Selection::new(desktop, clipboard))
}

fn block<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

fn clipboard(fake: &Fake) -> Option<String> {
    fake.clipboard.read().unwrap()
}

#[test]
fn copy_then_paste_restores_the_clipboard() {
    let (fake, selection) = setup(Some("helo"));
    assert_eq!(block(selection.copy()).content, "helo");
    assert_eq!(clipboard(&fake).as_deref(), Some("old"));
    assert_eq!(block(selection.paste("hello")).status, Status::Ok);
    assert_eq!(fake.pasted.lock().unwrap().as_deref(), Some("hello"));
    assert_eq!(clipboard(&fake).as_deref(), Some("old"));
}

#[test]
fn an_empty_selection_does_not_return_stale_content() {
    let (_, selection) = setup(None);
    assert_eq!(block(selection.copy()).code, Some("no_selection"));
}

#[test]
fn a_changed_frontmost_app_aborts_the_paste() {
    let (fake, selection) = setup(Some("x"));
    block(selection.copy());
    fake.front.store(2, Ordering::SeqCst);
    assert_eq!(block(selection.paste("y")).code, Some("app_changed"));
    assert!(fake.pasted.lock().unwrap().is_none());
    assert_eq!(clipboard(&fake).as_deref(), Some("old"));
}

#[test]
fn paste_needs_a_copy_and_missing_permission_is_explained() {
    let (fake, selection) = setup(Some("x"));
    assert_eq!(block(selection.paste("y")).code, Some("nothing_copied"));
    fake.allowed.store(false, Ordering::SeqCst);
    let result = block(selection.copy());
    assert!(result.message.unwrap().contains("Accessibility"));
}
