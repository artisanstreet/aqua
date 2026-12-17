use aqua_protocol::{Band, BarEdge, Bend, ControlBar, Fold, Posture, WindowId};
use aqua_shell::ShellEvent;
use aqua_shell_apple::looping::{callback_done, emit};
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2::{msg_send, sel};
use objc2_core_foundation::CGRect;
use objc2_foundation::{NSArray, NSObjectProtocol};
use objc2_ui_kit::{UITraitEnvironment, UIView};

const UNSPECIFIED_EDGE: isize = 0;
const INCLUDE_INACTIVE: usize = 1;

#[derive(Clone, Copy)]
enum Kind {
    Occlusion,
    Division,
}

struct Region {
    frame: CGRect,
    active: bool,
}

fn regions(view: &UIView, kind: Kind) -> Vec<Region> {
    let Some(class) = AnyClass::get(c"UIViewReservedRegionKind") else {
        return Vec::new();
    };
    let found: Retained<NSArray<AnyObject>> = unsafe {
        let kind: Retained<AnyObject> = match kind {
            Kind::Occlusion => msg_send![class, occlusionRegionKind],
            Kind::Division => msg_send![class, divisionRegionKind],
        };
        msg_send![view, reservedRegionsOfKind: &*kind, options: INCLUDE_INACTIVE]
    };
    found
        .iter()
        .map(|region| unsafe {
            let active: Bool = msg_send![&*region, isActive];
            Region {
                frame: msg_send![&*region, frame],
                active: active.as_bool(),
            }
        })
        .collect()
}

fn bar(view: &UIView) -> Option<ControlBar> {
    let traits = view.traitCollection();
    if !traits.respondsToSelector(sel!(verticalBarEdge)) {
        return None;
    }
    let edge: isize = unsafe { msg_send![&*traits, verticalBarEdge] };
    if edge == UNSPECIFIED_EDGE {
        return None;
    }
    let safe = view.safeAreaInsets();
    let (edge, width) = if safe.left > safe.right {
        (BarEdge::Left, safe.left)
    } else {
        (BarEdge::Right, safe.right)
    };
    if width <= 0.0 {
        return None;
    }
    let span = match edge {
        BarEdge::Left => (0.0, width),
        BarEdge::Right => {
            let right = view.bounds().size.width;
            (right - width, right)
        }
    };
    let covered: Vec<Band> = regions(view, Kind::Occlusion)
        .into_iter()
        .filter(|region| {
            let left = region.frame.origin.x;
            region.active && left < span.1 && left + region.frame.size.width > span.0
        })
        .map(|region| Band {
            start: region.frame.origin.y,
            end: region.frame.origin.y + region.frame.size.height,
        })
        .collect();
    let clear = Band {
        start: safe.top,
        end: view.bounds().size.height - safe.bottom,
    }
    .longest_clear_of(&covered);
    Some(ControlBar { edge, width, clear })
}

fn fold(view: &UIView) -> Option<Fold> {
    regions(view, Kind::Division)
        .into_iter()
        .next()
        .map(|region| {
            let bend = if region.active {
                Bend::Bent
            } else {
                Bend::Flat
            };
            let CGRect { origin, size } = region.frame;
            if size.height > size.width {
                let band = Band {
                    start: origin.x,
                    end: origin.x + size.width,
                };
                Fold::Upright(band, bend)
            } else {
                let band = Band {
                    start: origin.y,
                    end: origin.y + size.height,
                };
                Fold::Level(band, bend)
            }
        })
}

pub(crate) fn refresh(id: WindowId, view: &UIView) {
    let posture = Posture {
        bar: bar(view),
        fold: fold(view),
    };
    let changed = crate::state::window(id, |window| {
        let changed = window.reported.posture != posture;
        window.reported.posture = posture;
        changed
    });
    if changed == Some(true) {
        emit(id, ShellEvent::PostureChanged(posture));
    }
}

pub(crate) fn follow_hinge(id: WindowId, view: &UIView) {
    let Some(class) = AnyClass::get(c"UIHingeInteraction") else {
        return;
    };
    let moved = block2::RcBlock::new(move |_: *mut AnyObject, _: *mut AnyObject| {
        if let Some(view) = crate::state::window(id, |window| window.view.clone()) {
            refresh(id, &view);
            callback_done();
        }
    });
    unsafe {
        let blank: Allocated<AnyObject> = msg_send![class, alloc];
        let interaction: Retained<AnyObject> = msg_send![blank, initWithUpdateHandler: &*moved];
        let _: () = msg_send![view, addInteraction: &*interaction];
    }
}
