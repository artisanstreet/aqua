use aqua_core::CursorIcon;
use aqua_protocol::WindowId;
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use objc2::{sel, AnyThread, ClassType};
use objc2_app_kit::{
    NSCompositingOperation, NSCursor, NSCursorFrameResizeDirections, NSCursorFrameResizePosition,
    NSImage,
};
use objc2_foundation::{
    ns_string, NSDictionary, NSNumber, NSPoint, NSRect, NSSize, NSString, NSURL,
};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

const SYSTEM_CURSORS: &str = "/System/Library/Frameworks/ApplicationServices.framework/Versions/A/Frameworks/HIServices.framework/Versions/A/Resources/cursors";

thread_local! {
    static HIDDEN: Cell<bool> = const { Cell::new(false) };
    static CURRENT: Cell<Option<CursorIcon>> = const { Cell::new(None) };
    static LOADED: RefCell<BTreeMap<&'static str, Option<Retained<NSCursor>>>> =
        const { RefCell::new(BTreeMap::new()) };
}

fn number(info: &NSDictionary<NSString, AnyObject>, key: &NSString) -> Option<f64> {
    info.objectForKey(key)?
        .downcast::<NSNumber>()
        .ok()
        .map(|number| number.as_f64())
}

fn first_frame(strip: Retained<NSImage>, frames: f64) -> Retained<NSImage> {
    let NSSize { width, height } = strip.size();
    let frame = NSSize::new(width, height / frames);
    let source = NSRect::new(NSPoint::new(0.0, height - frame.height), frame);
    NSImage::imageWithSize_flipped_drawingHandler(
        frame,
        false,
        &RcBlock::new(move |target: NSRect| {
            strip.drawInRect_fromRect_operation_fraction(
                target,
                source,
                NSCompositingOperation::SourceOver,
                1.0,
            );
            Bool::YES
        }),
    )
}

fn load(name: &str) -> Option<Retained<NSCursor>> {
    let folder = format!("{SYSTEM_CURSORS}/{name}");
    let url = NSURL::fileURLWithPath(&NSString::from_str(&format!("{folder}/info.plist")));
    let info =
        unsafe { NSDictionary::<NSString, AnyObject>::dictionaryWithContentsOfURL_error(&url) }
            .inspect_err(|error| eprintln!("aqua: system cursor {name} is unavailable: {error}"))
            .ok()?;
    let strip = NSImage::initWithContentsOfFile(
        NSImage::alloc(),
        &NSString::from_str(&format!("{folder}/cursor.pdf")),
    )?;
    let hotspot = NSPoint::new(
        number(&info, ns_string!("hotx"))?,
        number(&info, ns_string!("hoty"))?,
    );
    let image = match number(&info, ns_string!("frames")) {
        Some(frames) if frames > 1.0 => first_frame(strip, frames),
        _ => strip,
    };
    Some(NSCursor::initWithImage_hotSpot(
        NSCursor::alloc(),
        &image,
        hotspot,
    ))
}

fn system(name: &'static str) -> Option<Retained<NSCursor>> {
    LOADED.with_borrow_mut(|loaded| loaded.entry(name).or_insert_with(|| load(name)).clone())
}

fn frame_resize(position: NSCursorFrameResizePosition, legacy: &'static str) -> Retained<NSCursor> {
    match NSCursor::class().responds_to(sel!(frameResizeCursorFromPosition:inDirections:)) {
        true => NSCursor::frameResizeCursorFromPosition_inDirections(
            position,
            NSCursorFrameResizeDirections::All,
        ),
        false => system(legacy).unwrap_or_else(NSCursor::arrowCursor),
    }
}

#[allow(deprecated)]
pub(crate) fn native(icon: CursorIcon) -> Retained<NSCursor> {
    match icon {
        CursorIcon::Default | CursorIcon::Hidden => NSCursor::arrowCursor(),
        CursorIcon::Wait | CursorIcon::Progress => {
            system("busybutclickable").unwrap_or_else(NSCursor::arrowCursor)
        }
        CursorIcon::Help => system("help").unwrap_or_else(NSCursor::arrowCursor),
        CursorIcon::Text => NSCursor::IBeamCursor(),
        CursorIcon::Pointer => NSCursor::pointingHandCursor(),
        CursorIcon::Crosshair => NSCursor::crosshairCursor(),
        CursorIcon::Move => system("move").unwrap_or_else(NSCursor::openHandCursor),
        CursorIcon::Grab => NSCursor::openHandCursor(),
        CursorIcon::Grabbing => NSCursor::closedHandCursor(),
        CursorIcon::NotAllowed => NSCursor::operationNotAllowedCursor(),
        CursorIcon::EwResize | CursorIcon::ColResize => NSCursor::resizeLeftRightCursor(),
        CursorIcon::NsResize | CursorIcon::RowResize => NSCursor::resizeUpDownCursor(),
        CursorIcon::NwseResize => frame_resize(
            NSCursorFrameResizePosition::TopLeft,
            "resizenorthwestsoutheast",
        ),
        CursorIcon::NeswResize => frame_resize(
            NSCursorFrameResizePosition::TopRight,
            "resizenortheastsouthwest",
        ),
    }
}

fn show(icon: CursorIcon) {
    if CURRENT.get() == Some(icon) {
        return;
    }
    CURRENT.set(Some(icon));
    let hide = icon == CursorIcon::Hidden;
    match (HIDDEN.replace(hide), hide) {
        (false, true) => NSCursor::hide(),
        (true, false) => NSCursor::unhide(),
        _ => {}
    }
    native(icon).set();
}

pub(crate) fn apply(id: WindowId) {
    let wanted =
        crate::state::window(id, |window| window.pointer.inside.then_some(window.cursor)).flatten();
    if let Some(icon) = wanted {
        show(icon);
    }
}

pub(crate) fn reset() {
    CURRENT.set(None);
    show(CursorIcon::Default);
}

#[cfg(feature = "testing")]
pub(crate) fn current() -> Option<CursorIcon> {
    let shown = NSCursor::currentCursor();
    [
        CursorIcon::Text,
        CursorIcon::Pointer,
        CursorIcon::Crosshair,
        CursorIcon::Grabbing,
        CursorIcon::Grab,
        CursorIcon::NotAllowed,
        CursorIcon::EwResize,
        CursorIcon::NsResize,
        CursorIcon::Default,
    ]
    .into_iter()
    .find(|icon| native(*icon) == shown)
}
