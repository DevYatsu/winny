//! Draws the shared view model with AppKit.

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSColor, NSFont, NSTextField, NSView};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

use super::button::ActionButton;
use super::glass;
use super::glyph::{self, Glyph};
use super::panel::{Anchor, FloatingPanel};
use super::sheet;
use crate::core::view::{Hud, Icon, Renderer, Sheet, UiAction, ViewModel};

const HUD_SIZE: f64 = glyph::SIZE;
/// Half the height: a circle, or a capsule when there is a caption.
const HUD_RADIUS: f64 = HUD_SIZE / 2.0;
const CAPTION_PADDING: f64 = 18.0;
pub struct MacRenderer {
    mtm: MainThreadMarker,
    anchor: Anchor,
    hud: FloatingPanel,
    shown: ViewModel,
    /// The glyph on screen, kept to move it without rebuilding the panel.
    glyph: Option<Glyph>,
    sheet: FloatingPanel,
    /// Keeps the sheet's button targets alive while it is on screen.
    buttons: Vec<ActionButton>,
    on_action: fn(UiAction),
}

impl MacRenderer {
    pub fn new(mtm: MainThreadMarker, on_action: fn(UiAction)) -> Self {
        let anchor = Anchor::new();
        Self {
            mtm,
            anchor: anchor.clone(),
            hud: FloatingPanel::new(mtm, anchor.clone()),
            shown: ViewModel::default(),
            glyph: None,
            sheet: FloatingPanel::new(mtm, anchor),
            buttons: Vec::new(),
            on_action,
        }
    }

    pub fn has_custom_position(&self) -> bool {
        self.anchor.is_set()
    }

    pub fn reset_position(&self) {
        self.anchor.clear();
    }

    fn render_sheet(&mut self, sheet: Option<&Sheet>) {
        match sheet {
            Some(sheet) => {
                let (content, buttons) = sheet::view(self.mtm, sheet, self.on_action);
                self.sheet.show(&content);
                self.buttons = buttons;
            }
            None => {
                self.sheet.hide();
                self.buttons.clear();
            }
        }
    }

    fn render_hud(&mut self, hud: &Hud) {
        let (content, glyph) = hud_view(self.mtm, hud);
        self.hud
            .show(&glass::background(self.mtm, &content, HUD_RADIUS));
        self.glyph = Some(glyph);
    }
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
            NSFont::smallSystemFontSize(),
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
        // One thing on screen at a time: a sheet takes the HUD's place.
        let visible = |model: &ViewModel| match model.sheet {
            Some(_) => None,
            None => model.hud.clone(),
        };
        match (visible(view), visible(&self.shown), &self.glyph) {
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
            ) if caption == old => glyph.set_level(level, true),
            (Some(hud), ..) => self.render_hud(&hud),
            (None, ..) => {
                self.glyph = None;
                self.hud.hide();
            }
        }
        if view.sheet != self.shown.sheet {
            self.render_sheet(view.sheet.as_ref());
        }
        self.shown = view.clone();
    }
}

pub(super) fn rect(x: f64, y: f64, width: f64, height: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
}
