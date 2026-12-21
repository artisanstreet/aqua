use std::time::Duration;

use aqua_core::{
    ClickSettings, ContactSize, Phase, Point, PointerButton, PointerDetail, PointerKind, Pressure,
    Reading, ScrollDelta, TangentialPressure, Tilt, Twist,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct BrowserPointer {
    pub(crate) kind: PointerKind,
    pub(crate) pressure: f32,
    pub(crate) tangential_pressure: f32,
    pub(crate) tilt_x: i32,
    pub(crate) tilt_y: i32,
    pub(crate) twist: i32,
    pub(crate) width: i32,
    pub(crate) height: i32,
}

pub(crate) fn pointer_kind(pointer_type: &str) -> PointerKind {
    match pointer_type {
        "touch" => PointerKind::Touch,
        "pen" => PointerKind::Pen,
        _ => PointerKind::Mouse,
    }
}

pub(crate) fn pointer_button(button: i16) -> Option<PointerButton> {
    match button {
        0 => Some(PointerButton::Primary),
        1 => Some(PointerButton::Middle),
        2 => Some(PointerButton::Secondary),
        other => u8::try_from(other).ok().map(PointerButton::Extra),
    }
}

pub(crate) fn pointer_detail(pointer: BrowserPointer) -> PointerDetail {
    let pressure = Reading::from(Pressure::new(pointer.pressure));
    let contact = (pointer.width > 1 || pointer.height > 1)
        .then(|| ContactSize::new(pointer.width as f32, pointer.height as f32))
        .flatten();
    match pointer.kind {
        PointerKind::Mouse => PointerDetail::NOT_REPORTED,
        PointerKind::Pen => PointerDetail {
            pressure,
            tangential_pressure: TangentialPressure::new(pointer.tangential_pressure).into(),
            tilt: Tilt::new(pointer.tilt_x as f32, pointer.tilt_y as f32).into(),
            twist: Twist::new(pointer.twist as f32).into(),
            contact_size: Reading::NotReported,
        },
        PointerKind::Touch => PointerDetail {
            pressure,
            contact_size: contact.into(),
            ..PointerDetail::NOT_REPORTED
        },
    }
}

pub(crate) fn click_settings(kind: PointerKind) -> ClickSettings {
    let (interval, reach) = match kind {
        PointerKind::Mouse => return ClickSettings::default(),
        PointerKind::Pen => (Duration::from_millis(500), 8.0),
        PointerKind::Touch => (Duration::from_millis(350), 24.0),
    };
    ClickSettings::new(interval, Point::new(reach, reach))
        .expect("invariant: touch and pen click settings are positive and finite")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WheelUnit {
    Pixel,
    Line,
    Page,
}

impl WheelUnit {
    pub(crate) fn of(delta_mode: u32) -> Self {
        match delta_mode {
            1 => Self::Line,
            2 => Self::Page,
            _ => Self::Pixel,
        }
    }
}

const PAGE_OVERLAP: f32 = 0.875;
const MAGNIFY_PIXELS_PER_E: f32 = 100.0;
const MAGNIFY_STEP_LIMIT: f32 = 50.0;
const MAGNIFY_GAP_MS: f64 = 250.0;

pub(crate) fn wheel_delta(unit: WheelUnit, x: f64, y: f64, page: (f32, f32)) -> ScrollDelta {
    let (x, y) = (x as f32, y as f32);
    match unit {
        WheelUnit::Pixel => ScrollDelta::Pixels { x, y },
        WheelUnit::Line => ScrollDelta::Lines { x, y },
        WheelUnit::Page => ScrollDelta::Pixels {
            x: x * page.0 * PAGE_OVERLAP,
            y: y * page.1 * PAGE_OVERLAP,
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum WheelAction {
    Scroll(ScrollDelta),
    Magnify { phase: Phase, ratio: f32 },
}

impl WheelAction {
    pub(crate) fn blocks_default(self, handled: bool, over_scroller: bool) -> bool {
        handled || (over_scroller && matches!(self, Self::Magnify { .. }))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct WheelOutcome {
    pub(crate) ended: Option<Point>,
    pub(crate) action: WheelAction,
}

#[derive(Debug, Default)]
pub(crate) struct WheelGestures {
    pinch: Option<(f64, Point)>,
}

impl WheelGestures {
    pub(crate) fn remaining_ms(&self, now_ms: impl FnOnce() -> f64) -> Option<f64> {
        self.pinch
            .map(|(last, _)| (last + MAGNIFY_GAP_MS - now_ms()).max(0.0))
    }

    pub(crate) fn wheel(
        &mut self,
        delta: ScrollDelta,
        control: bool,
        at: Point,
        time_ms: f64,
    ) -> WheelOutcome {
        let ended = if !control || self.remaining_ms(|| time_ms) == Some(0.0) {
            self.end()
        } else {
            None
        };
        let action = match control {
            false => WheelAction::Scroll(delta),
            true => {
                let phase = match self.pinch.replace((time_ms, at)) {
                    Some(_) => Phase::Changed,
                    None => Phase::Began,
                };
                let step = delta
                    .logical()
                    .y
                    .clamp(-MAGNIFY_STEP_LIMIT, MAGNIFY_STEP_LIMIT);
                WheelAction::Magnify {
                    phase,
                    ratio: (-step / MAGNIFY_PIXELS_PER_E).exp(),
                }
            }
        };
        WheelOutcome { ended, action }
    }

    pub(crate) fn end(&mut self) -> Option<Point> {
        self.pinch.take().map(|(_, place)| place)
    }
}
