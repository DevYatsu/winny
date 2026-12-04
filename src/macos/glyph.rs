//! What the HUD draws in its middle: a live waveform while listening, pulsing
//! dots while working, and a symbol for every other state. Each state has its
//! own shape, so none relies on color alone.

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAccessibility, NSAnimatablePropertyContainer, NSAnimationContext, NSBox, NSBoxType, NSColor,
    NSImage, NSImageSymbolConfiguration, NSImageView, NSTitlePosition, NSView, NSWorkspace,
};
use objc2_foundation::{NSNumber, NSString, ns_string};
use objc2_quartz_core::{CABasicAnimation, CAMediaTiming};

use super::render::rect;
use crate::core::level::STEPS;
use crate::core::view::Icon;

/// Side of the square the glyph is centred in.
pub const SIZE: f64 = 52.0;

const BAR_WIDTH: f64 = 4.0;
const BAR_GAP: f64 = 3.0;
const BAR_TALLEST: f64 = 24.0;
/// How far each bar rises relative to the middle one.
const SHAPE: [f64; 5] = [0.42, 0.72, 1.0, 0.72, 0.42];
/// Short enough to keep up with the audio buffers.
const BAR_SECONDS: f64 = 0.12;

const DOT: f64 = 6.0;
const DOT_GAP: f64 = 4.0;
const PULSE_SECONDS: f64 = 0.45;

const SYMBOL_POINTS: f64 = 22.0;
/// The Reduce Motion level indicator: one dot, small when quiet.
const CALM_QUIET: f64 = 8.0;
const CALM_SPEAKING: f64 = 18.0;

pub struct Glyph {
    pub view: Retained<NSView>,
    /// The parts that follow the microphone level.
    bars: Vec<Retained<NSBox>>,
}

pub(super) fn reduce_motion() -> bool {
    NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

impl Glyph {
    pub fn new(mtm: MainThreadMarker, icon: Icon, description: &str) -> Self {
        let view = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, SIZE, SIZE));
        view.setAccessibilityElement(true);
        view.setAccessibilityLabel(Some(&NSString::from_str(description)));
        let mut bars = Vec::new();
        match icon {
            Icon::Voice { level } => {
                let count = if reduce_motion() { 1 } else { SHAPE.len() };
                for _ in 0..count {
                    let bar = pill(mtm, &NSColor::systemBlueColor());
                    view.addSubview(&bar);
                    bars.push(bar);
                }
                let glyph = Self { view, bars };
                glyph.set_level(level, false);
                return glyph;
            }
            Icon::Waiting => dots(mtm, &view),
            Icon::Approval => symbol(
                mtm,
                &view,
                "hand.raised.fill",
                &NSColor::systemOrangeColor(),
            ),
            Icon::Reply => symbol(mtm, &view, "text.bubble.fill", &NSColor::systemBlueColor()),
            Icon::Check => symbol(mtm, &view, "checkmark", &NSColor::systemGreenColor()),
            Icon::Warning => symbol(
                mtm,
                &view,
                "exclamationmark.triangle.fill",
                &NSColor::systemOrangeColor(),
            ),
        }
        Self { view, bars }
    }

    /// Moves the waveform to a new level without rebuilding the panel.
    pub fn set_level(&self, level: u8, animate: bool) {
        if reduce_motion() {
            let side = if level == 0 {
                CALM_QUIET
            } else {
                CALM_SPEAKING
            };
            if let Some(dot) = self.bars.first() {
                dot.setCornerRadius(side / 2.0);
                dot.setFrame(centred(side));
            }
            return;
        }
        let loudness = f64::from(level) / f64::from(STEPS);
        let width = SHAPE.len() as f64 * (BAR_WIDTH + BAR_GAP) - BAR_GAP;
        NSAnimationContext::beginGrouping();
        NSAnimationContext::currentContext().setDuration(if animate { BAR_SECONDS } else { 0.0 });
        for (i, (bar, weight)) in self.bars.iter().zip(SHAPE).enumerate() {
            // At rest every bar is a round dot.
            let height = BAR_WIDTH + (BAR_TALLEST - BAR_WIDTH) * loudness * weight;
            let x = (SIZE - width) / 2.0 + i as f64 * (BAR_WIDTH + BAR_GAP);
            let frame = rect(x, (SIZE - height) / 2.0, BAR_WIDTH, height);
            if animate {
                bar.animator().setFrame(frame);
            } else {
                bar.setFrame(frame);
            }
        }
        NSAnimationContext::endGrouping();
    }
}

fn centred(side: f64) -> objc2_foundation::NSRect {
    rect((SIZE - side) / 2.0, (SIZE - side) / 2.0, side, side)
}

/// A filled shape with fully rounded ends, in a color that follows the theme.
fn pill(mtm: MainThreadMarker, color: &NSColor) -> Retained<NSBox> {
    let shape = NSBox::initWithFrame(NSBox::alloc(mtm), rect(0.0, 0.0, BAR_WIDTH, BAR_WIDTH));
    shape.setBoxType(NSBoxType::Custom);
    shape.setTitlePosition(NSTitlePosition::NoTitle);
    shape.setBorderWidth(0.0);
    shape.setCornerRadius(BAR_WIDTH / 2.0);
    shape.setFillColor(color);
    shape
}

/// Three dots that brighten one after another.
fn dots(mtm: MainThreadMarker, view: &NSView) {
    let width = 3.0 * DOT + 2.0 * DOT_GAP;
    let animate = !reduce_motion();
    for i in 0..3 {
        let dot = pill(mtm, &NSColor::systemBlueColor());
        let x = (SIZE - width) / 2.0 + f64::from(i) * (DOT + DOT_GAP);
        dot.setFrame(rect(x, (SIZE - DOT) / 2.0, DOT, DOT));
        dot.setCornerRadius(DOT / 2.0);
        view.addSubview(&dot);
        if animate {
            dot.setWantsLayer(true);
            if let Some(layer) = dot.layer() {
                let pulse = CABasicAnimation::animationWithKeyPath(Some(ns_string!("opacity")));
                // SAFETY: `opacity` animates between numbers.
                unsafe {
                    pulse.setFromValue(Some(&NSNumber::new_f64(0.25)));
                    pulse.setToValue(Some(&NSNumber::new_f64(1.0)));
                }
                pulse.setDuration(PULSE_SECONDS);
                pulse.setAutoreverses(true);
                pulse.setRepeatCount(f32::INFINITY);
                // Starting each dot later in the cycle makes a travelling wave.
                pulse.setTimeOffset(f64::from(2 - i) * PULSE_SECONDS * 0.45);
                layer.addAnimation_forKey(&pulse, Some(ns_string!("pulse")));
            }
        }
    }
}

fn symbol(mtm: MainThreadMarker, view: &NSView, name: &str, color: &NSColor) {
    let image = NSImageView::initWithFrame(NSImageView::alloc(mtm), rect(0.0, 0.0, SIZE, SIZE));
    image.setImage(
        NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str(name),
            None,
        )
        .as_deref(),
    );
    // SAFETY: reading an immutable AppKit constant.
    let weight = unsafe { objc2_app_kit::NSFontWeightSemibold };
    image.setSymbolConfiguration(Some(
        &NSImageSymbolConfiguration::configurationWithPointSize_weight(SYMBOL_POINTS, weight),
    ));
    image.setContentTintColor(Some(color));
    // The container carries the label.
    image.setAccessibilityElement(false);
    view.addSubview(&image);
}
