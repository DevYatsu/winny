//! Draws the shared view model with AppKit.

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSColor, NSFont, NSScreen, NSTextField, NSView};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

use super::button::ActionButton;
use super::glass;
use super::glyph::{self, Glyph};
use super::panel::FloatingPanel;
use super::sheet;
use crate::core::view::{Hud, Icon, Renderer, Sheet, UiAction, ViewModel};

const HUD_SIZE: f64 = glyph::SIZE;
/// Half the height: a circle, or a capsule when there is a caption.
const HUD_RADIUS: f64 = HUD_SIZE / 2.0;
const CAPTION_PADDING: f64 = 24.0;
/// Space between the HUD and the sheet.
const GAP: f64 = 10.0;
/// Space kept free under a tall sheet.
const MARGIN: f64 = 16.0;

pub struct MacRenderer {
    mtm: MainThreadMarker,
    hud: FloatingPanel,
    shown: ViewModel,
    /// The glyph on screen, kept to move it without rebuilding the panel.
    glyph: Option<Glyph>,
    /// How far the HUD sits above the middle of the screen, to make room for a
    /// tall sheet under it.
    lift: f64,
    sheet: FloatingPanel,
    /// Keeps the sheet's button targets alive while it is on screen.
    buttons: Vec<ActionButton>,
    on_action: fn(UiAction),
}

impl MacRenderer {
    pub fn new(mtm: MainThreadMarker, on_action: fn(UiAction)) -> Self {
        Self {
            mtm,
            hud: FloatingPanel::new(mtm),
            shown: ViewModel::default(),
            glyph: None,
            lift: 0.0,
            sheet: FloatingPanel::new(mtm),
            buttons: Vec::new(),
            on_action,
        }
    }

    fn render_sheet(&mut self, sheet: Option<&Sheet>) {
        match sheet {
            Some(sheet) => {
                let (content, buttons) = sheet::view(self.mtm, sheet, self.on_action);
                self.lift = lift(self.mtm, content.frame().size.height);
                self.sheet.show(&content, self.lift - HUD_SIZE / 2.0 - GAP);
                self.buttons = buttons;
            }
            None => {
                self.lift = 0.0;
                self.sheet.hide();
                self.buttons.clear();
            }
        }
    }

    fn hud_top(&self) -> f64 {
        self.lift + HUD_SIZE / 2.0
    }

    fn render_hud(&mut self, hud: &Hud) {
        let (content, glyph) = hud_view(self.mtm, hud);
        self.hud.show(
            &glass::background(self.mtm, &content, HUD_RADIUS),
            self.hud_top(),
        );
        self.glyph = Some(glyph);
    }
}

/// The HUD stays in the middle unless a sheet would not fit below it.
fn lift(mtm: MainThreadMarker, sheet_height: f64) -> f64 {
    let below = HUD_SIZE / 2.0 + GAP + sheet_height + MARGIN;
    NSScreen::mainScreen(mtm).map_or(0.0, |screen| {
        (below - screen.visibleFrame().size.height / 2.0).max(0.0)
    })
}

/// The HUD content, without its background.
pub fn hud_view(mtm: MainThreadMarker, hud: &Hud) -> (Retained<NSView>, Glyph) {
    let content = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, HUD_SIZE, HUD_SIZE));
    let glyph = Glyph::new(mtm, hud.icon, &hud.accessibility_label);
    content.addSubview(&glyph.view);

    if let Some(caption) = &hud.caption {
        let text = NSTextField::labelWithString(&NSString::from_str(caption), mtm);
        // SAFETY: reading an immutable AppKit constant.
        let weight = unsafe { objc2_app_kit::NSFontWeightMedium };
        text.setFont(Some(&NSFont::systemFontOfSize_weight(
            NSFont::systemFontSize(),
            weight,
        )));
        text.setTextColor(Some(&NSColor::labelColor()));
        text.sizeToFit();
        let size = text.frame().size;
        text.setFrameOrigin(NSPoint::new(HUD_SIZE - 4.0, (HUD_SIZE - size.height) / 2.0));
        content.setFrameSize(NSSize::new(
            HUD_SIZE - 4.0 + size.width + CAPTION_PADDING,
            HUD_SIZE,
        ));
        content.addSubview(&text);
    }
    (content, glyph)
}

impl Renderer for MacRenderer {
    fn render(&mut self, view: &ViewModel) {
        if *view == self.shown {
            return;
        }
        match (&view.hud, &self.shown.hud, &self.glyph) {
            (new, old, _) if new == old => {}
            // The microphone level changes often: only the bars move.
            (
                Some(Hud {
                    icon: Icon::Voice { level },
                    caption,
                    ..
                }),
                Some(Hud {
                    icon: Icon::Voice { .. },
                    caption: old,
                    ..
                }),
                Some(glyph),
            ) if caption == old => glyph.set_level(*level, true),
            (Some(hud), ..) => self.render_hud(hud),
            (None, ..) => {
                self.glyph = None;
                self.hud.hide();
            }
        }
        if view.sheet != self.shown.sheet {
            self.render_sheet(view.sheet.as_ref());
            if self.hud.is_visible() {
                self.hud.move_to(self.hud_top());
            }
        }
        self.shown = view.clone();
    }
}

pub(super) fn rect(x: f64, y: f64, width: f64, height: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
}
