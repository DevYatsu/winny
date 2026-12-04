//! Draws the shared view model with AppKit.

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSColor, NSFont, NSImage, NSImageSymbolConfiguration, NSImageView, NSTextField, NSView,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

use super::glass;
use super::panel::FloatingPanel;
use crate::core::view::{Hud, Icon, Renderer, ViewModel};

const HUD_SIZE: f64 = 72.0;
const HUD_RADIUS: f64 = 22.0;
const ICON_POINTS: f64 = 30.0;
const PADDING: f64 = 14.0;

pub struct MacRenderer {
    mtm: MainThreadMarker,
    hud: FloatingPanel,
    shown: ViewModel,
}

impl MacRenderer {
    pub fn new(mtm: MainThreadMarker) -> Self {
        Self {
            mtm,
            hud: FloatingPanel::new(mtm),
            shown: ViewModel::default(),
        }
    }

    fn hud_view(&self, hud: &Hud) -> Retained<NSView> {
        let mtm = self.mtm;
        let label = NSString::from_str(&hud.accessibility_label);
        let icon = symbol(mtm, symbol_name(hud.icon), &label);
        icon.setFrame(rect(0.0, 0.0, HUD_SIZE, HUD_SIZE));

        let content = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, HUD_SIZE, HUD_SIZE));
        content.addSubview(&icon);

        if let Some(caption) = &hud.caption {
            let text = NSTextField::labelWithString(&NSString::from_str(caption), mtm);
            text.setFont(Some(&NSFont::systemFontOfSize(NSFont::systemFontSize())));
            text.setTextColor(Some(&NSColor::labelColor()));
            text.sizeToFit();
            let size = text.frame().size;
            text.setFrameOrigin(NSPoint::new(HUD_SIZE, (HUD_SIZE - size.height) / 2.0));
            content.setFrameSize(NSSize::new(HUD_SIZE + size.width + PADDING, HUD_SIZE));
            content.addSubview(&text);
        }
        glass::background(mtm, &content, HUD_RADIUS)
    }
}

impl Renderer for MacRenderer {
    fn render(&mut self, view: &ViewModel) {
        if *view == self.shown {
            return;
        }
        match &view.hud {
            Some(hud) => self.hud.show(&self.hud_view(hud), 0.0),
            None => self.hud.hide(),
        }
        self.shown = view.clone();
    }
}

fn symbol_name(icon: Icon) -> &'static str {
    match icon {
        Icon::Speaker => "speaker.wave.3.fill",
    }
}

fn symbol(mtm: MainThreadMarker, name: &str, description: &NSString) -> Retained<NSImageView> {
    let view = NSImageView::initWithFrame(NSImageView::alloc(mtm), rect(0.0, 0.0, 0.0, 0.0));
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(name),
        Some(description),
    );
    view.setImage(image.as_deref());
    // SAFETY: reading an immutable AppKit constant.
    let weight = unsafe { objc2_app_kit::NSFontWeightMedium };
    view.setSymbolConfiguration(Some(
        &NSImageSymbolConfiguration::configurationWithPointSize_weight(ICON_POINTS, weight),
    ));
    view.setContentTintColor(Some(&NSColor::labelColor()));
    view
}

pub(super) fn rect(x: f64, y: f64, width: f64, height: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
}
