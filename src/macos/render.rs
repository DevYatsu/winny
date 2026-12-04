//! Draws the shared view model with AppKit.

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAccessibility, NSColor, NSFont, NSImage, NSImageSymbolConfiguration, NSImageView,
    NSProgressIndicator, NSProgressIndicatorStyle, NSTextField, NSView, NSWorkspace,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

use super::button::ActionButton;
use super::glass;
use super::panel::FloatingPanel;
use super::sheet;
use crate::core::level;
use crate::core::view::{Hud, Icon, Renderer, Sheet, UiAction, ViewModel};

const HUD_SIZE: f64 = 72.0;
const HUD_RADIUS: f64 = 22.0;
const ICON_POINTS: f64 = 30.0;
const PADDING: f64 = 14.0;
const SPINNER_SIZE: f64 = 32.0;
/// Space between the HUD and the sheet.
const GAP: f64 = 8.0;

pub struct MacRenderer {
    mtm: MainThreadMarker,
    hud: FloatingPanel,
    shown: ViewModel,
    /// The icon on screen, kept to update it without rebuilding the panel.
    icon: Option<Retained<NSImageView>>,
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
            icon: None,
            sheet: FloatingPanel::new(mtm),
            buttons: Vec::new(),
            on_action,
        }
    }

    fn render_sheet(&mut self, sheet: Option<&Sheet>) {
        match sheet {
            Some(sheet) => {
                let (content, buttons) = sheet::view(self.mtm, sheet, self.on_action);
                self.sheet.show(&content, HUD_SIZE + GAP);
                self.buttons = buttons;
            }
            None => {
                self.sheet.hide();
                self.buttons.clear();
            }
        }
    }

    fn hud_view(&mut self, hud: &Hud) -> Retained<NSView> {
        let mtm = self.mtm;
        let label = NSString::from_str(&hud.accessibility_label);
        let icon = symbol(mtm);
        set_symbol(&icon, hud.icon, &label);
        icon.setFrame(rect(0.0, 0.0, HUD_SIZE, HUD_SIZE));

        let content = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, HUD_SIZE, HUD_SIZE));
        if hud.icon == Icon::Waiting && !reduce_motion() {
            content.addSubview(&spinner(mtm, &label));
            self.icon = None;
        } else {
            content.addSubview(&icon);
            self.icon = Some(icon);
        }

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
        match (&view.hud, &self.shown.hud, &self.icon) {
            // The microphone level changes often: swap only the image.
            (new, old, _) if new == old => {}
            (Some(new), Some(old), Some(icon))
                if new.caption == old.caption
                    && matches!(new.icon, Icon::Speaker { .. })
                    && matches!(old.icon, Icon::Speaker { .. }) =>
            {
                set_symbol(
                    icon,
                    new.icon,
                    &NSString::from_str(&new.accessibility_label),
                );
            }
            (Some(hud), ..) => {
                let content = self.hud_view(hud);
                self.hud.show(&content, 0.0);
            }
            (None, ..) => {
                self.icon = None;
                self.hud.hide();
            }
        }
        if view.sheet != self.shown.sheet {
            self.render_sheet(view.sheet.as_ref());
        }
        self.shown = view.clone();
    }
}

/// The SF Symbol name and, for variable symbols, how much of it is lit.
fn symbol_for(icon: Icon, reduce_motion: bool) -> (&'static str, f64) {
    match icon {
        // Reduce Motion: one steady arc that only tells speech from silence.
        Icon::Speaker { arcs: 0 } if reduce_motion => ("speaker.fill", 1.0),
        Icon::Speaker { .. } if reduce_motion => ("speaker.wave.1.fill", 1.0),
        Icon::Speaker { arcs } => (
            "speaker.wave.3.fill",
            f64::from(arcs) / f64::from(level::ARCS),
        ),
        Icon::Waiting => ("ellipsis", 1.0),
        Icon::Approval => ("hand.raised.fill", 1.0),
        Icon::Reply => ("text.bubble", 1.0),
        Icon::Check => ("checkmark", 1.0),
        Icon::Warning => ("exclamationmark.triangle.fill", 1.0),
    }
}

fn symbol(mtm: MainThreadMarker) -> Retained<NSImageView> {
    let view = NSImageView::initWithFrame(NSImageView::alloc(mtm), rect(0.0, 0.0, 0.0, 0.0));
    // SAFETY: reading an immutable AppKit constant.
    let weight = unsafe { objc2_app_kit::NSFontWeightMedium };
    view.setSymbolConfiguration(Some(
        &NSImageSymbolConfiguration::configurationWithPointSize_weight(ICON_POINTS, weight),
    ));
    view.setContentTintColor(Some(&NSColor::labelColor()));
    view
}

fn set_symbol(view: &NSImageView, icon: Icon, description: &NSString) {
    let (name, value) = symbol_for(icon, reduce_motion());
    let image = NSImage::imageWithSystemSymbolName_variableValue_accessibilityDescription(
        &NSString::from_str(name),
        value,
        Some(description),
    );
    view.setImage(image.as_deref());
}

fn reduce_motion() -> bool {
    NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

/// An animated activity indicator, centred in the HUD.
fn spinner(mtm: MainThreadMarker, description: &NSString) -> Retained<NSProgressIndicator> {
    let inset = (HUD_SIZE - SPINNER_SIZE) / 2.0;
    let spinner = NSProgressIndicator::initWithFrame(
        NSProgressIndicator::alloc(mtm),
        rect(inset, inset, SPINNER_SIZE, SPINNER_SIZE),
    );
    spinner.setStyle(NSProgressIndicatorStyle::Spinning);
    spinner.setAccessibilityLabel(Some(description));
    // SAFETY: no sender is required.
    unsafe { spinner.startAnimation(None) };
    spinner
}

pub(super) fn rect(x: f64, y: f64, width: f64, height: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
}
