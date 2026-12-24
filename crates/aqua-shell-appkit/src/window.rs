use crate::access::AccessHooks;
use crate::looping::{emit, Waker};
use crate::model::drop::DropTarget;
use crate::model::fullscreen::{self, Fullscreen, Step};
use crate::model::presence::{Change, Occlusion};
use crate::output::{monitor_of, primary_height, refresh_of, Monitor};
use crate::state::{self, Pointer, Reported, Spec, WindowState};
use crate::text_input::{ScreenRect, TextInputClient};
use crate::unsupported::Unsupported;
use crate::view::AquaView;
use crate::window_class::{occlusion_of, AquaWindow, WindowDelegate};
use aqua_core::{ClickSettings, CursorIcon};
use aqua_protocol::{DragRegions, MaterialCapability, WindowId, WindowMaterial};
use aqua_shell::{Chrome, ShellError, ShellEvent, WindowKind, WindowOptions};
use aqua_shell_apple::lease::{self, LayerGeometry, LayerLease};
use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::runtime::NSObjectProtocol;
use objc2::runtime::ProtocolObject;
use objc2::DefinedClass;
use objc2::{AnyThread, ClassType, MainThreadOnly};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSColor, NSPasteboardTypeFileURL, NSTrackingArea, NSTrackingAreaOptions,
    NSWindowCollectionBehavior, NSWindowLevel, NSWindowOrderingMode, NSWindowStyleMask,
    NSWindowTabbingMode, NSWindowTitleVisibility,
};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSVisualEffectBlendingMode, NSVisualEffectMaterial,
    NSVisualEffectView,
};
use objc2_foundation::{MainThreadMarker, NSArray, NSPoint, NSRect, NSSize, NSString};
use objc2_quartz_core::{kCAGravityTopLeft, CAMetalLayer};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const FLOATING_LEVEL: NSWindowLevel = 3;
const NORMAL_LEVEL: NSWindowLevel = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Window {
    id: WindowId,
}

fn main_thread(call: &'static str) -> Result<MainThreadMarker, ShellError> {
    MainThreadMarker::new()
        .ok_or_else(|| ShellError::AppKit(call, "AppKit windows live on the main thread".into()))
}

fn marker() -> MainThreadMarker {
    MainThreadMarker::new().expect("invariant: Window handles are used on the main thread")
}

fn style_of(options: &WindowOptions) -> NSWindowStyleMask {
    if options.kind == WindowKind::Popup {
        return NSWindowStyleMask::Borderless;
    }
    let mut style = NSWindowStyleMask::Titled;
    if options.closable {
        style |= NSWindowStyleMask::Closable;
    }
    if options.minimizable {
        style |= NSWindowStyleMask::Miniaturizable;
    }
    if options.resizable && options.kind == WindowKind::Normal {
        style |= NSWindowStyleMask::Resizable;
    }
    if options.chrome == Chrome::Custom {
        style |= NSWindowStyleMask::FullSizeContentView;
    }
    style
}

fn metal_layer(view: &AquaView) -> Retained<CAMetalLayer> {
    view.setWantsLayer(true);
    view.layer()
        .expect("invariant: a layer-backed view has a layer")
        .downcast::<CAMetalLayer>()
        .expect("invariant: AquaView backs itself with a CAMetalLayer")
}

fn track_pointer(view: &AquaView) {
    let options = NSTrackingAreaOptions::MouseMoved
        | NSTrackingAreaOptions::MouseEnteredAndExited
        | NSTrackingAreaOptions::CursorUpdate
        | NSTrackingAreaOptions::ActiveAlways
        | NSTrackingAreaOptions::InVisibleRect;
    let area = unsafe {
        NSTrackingArea::initWithRect_options_owner_userInfo(
            NSTrackingArea::alloc(),
            NSRect::ZERO,
            options,
            Some(view),
            None,
        )
    };
    view.addTrackingArea(&area);
}

fn appearance(dark: bool) -> Option<Retained<NSAppearance>> {
    let name = match dark {
        true => unsafe { NSAppearanceNameDarkAqua },
        false => unsafe { NSAppearanceNameAqua },
    };
    NSAppearance::appearanceNamed(name)
}

fn point_of_physical(mtm: MainThreadMarker, (x, y): (i32, i32), scale: f64) -> NSPoint {
    NSPoint::new(
        f64::from(x) / scale,
        primary_height(mtm) - f64::from(y) / scale,
    )
}

fn top_left_physical(mtm: MainThreadMarker, frame: NSRect, scale: f64) -> (i32, i32) {
    let top = primary_height(mtm) - frame.origin.y - frame.size.height;
    (
        (frame.origin.x * scale).round() as i32,
        (top * scale).round() as i32,
    )
}

pub(crate) fn occlusion(id: WindowId) -> Occlusion {
    state::native(id).map_or(Occlusion::Covered, |native| occlusion_of(&native))
}

fn backing_scale(id: WindowId, native: &AquaWindow) -> f64 {
    #[cfg(feature = "testing")]
    if let Some(scale) = crate::testing::scale_override(id) {
        return scale;
    }
    let _ = id;
    native.backingScaleFactor()
}

pub(crate) fn refresh_metrics(id: WindowId) {
    let Some((native, view, layer, reported, geometry)) = state::window(id, |window| {
        (
            window.native.clone(),
            window.view.clone(),
            window.layer.clone(),
            window.reported,
            window.geometry.clone(),
        )
    }) else {
        return;
    };
    let scale = backing_scale(id, &native);
    let size = view.bounds().size;
    let physical = (
        (size.width * scale).round().max(1.0) as u32,
        (size.height * scale).round().max(1.0) as u32,
    );
    let refresh = native.screen().and_then(|screen| refresh_of(&screen));
    layer.setContentsScale(scale);
    lease::update(&geometry, |geometry| {
        geometry.logical = (size.width, size.height);
        geometry.physical = physical;
        geometry.scale = scale;
        geometry.refresh = refresh;
    });
    state::window(id, |window| {
        window.reported.scale = Some(scale);
        window.reported.physical = Some(physical);
    });
    if reported.scale != Some(scale) {
        emit(id, ShellEvent::ScaleChanged { scale });
    }
    if reported.physical != Some(physical) || reported.scale != Some(scale) {
        emit(
            id,
            ShellEvent::Resized {
                width: physical.0,
                height: physical.1,
            },
        );
    }
    report_maximized(id);
}

pub(crate) fn report_position(id: WindowId) {
    let Some(native) = state::native(id) else {
        return;
    };
    let position = top_left_physical(marker(), native.frame(), native.backingScaleFactor());
    let changed = state::window(id, |window| {
        let changed = window.reported.position != Some(position);
        window.reported.position = Some(position);
        changed
    });
    if changed == Some(true) {
        emit(
            id,
            ShellEvent::Moved {
                x: position.0,
                y: position.1,
            },
        );
    }
}

fn fullscreen_now(native: &AquaWindow) -> bool {
    native.styleMask().contains(NSWindowStyleMask::FullScreen)
}

fn maximized_now(native: &AquaWindow) -> bool {
    !fullscreen_now(native) && native.isZoomed()
}

fn follow_up(id: WindowId, generation: u64, delay: Duration) {
    let when = DispatchTime::try_from(delay)
        .expect("invariant: full screen delays fit in a dispatch time");
    DispatchQueue::main()
        .after(when, move || {
            advance_fullscreen(id, |state, fullscreen| {
                state.expired(generation, fullscreen)
            });
        })
        .expect("invariant: the main queue accepts delayed work");
}

fn advance_fullscreen(id: WindowId, change: impl FnOnce(Fullscreen, bool) -> (Fullscreen, Step)) {
    let Some(native) = state::native(id) else {
        return;
    };
    let fullscreen = fullscreen_now(&native);
    let step = state::window(id, |window| {
        let (next, step) = change(window.fullscreen, fullscreen);
        window.fullscreen = next;
        step
    })
    .unwrap_or(Step::Wait);
    match step {
        Step::Wait => {}
        Step::Toggle { generation } => {
            native.toggleFullScreen(None);
            follow_up(id, generation, fullscreen::START_LIMIT);
        }
        Step::Report => {
            report_maximized(id);
            crate::looping::callback_done();
        }
        Step::GiveUp { wanted } => {
            eprintln!(
                "aqua: window {id:?} stayed {} after {} full screen requests AppKit did not start",
                match wanted {
                    true => "windowed",
                    false => "in full screen",
                },
                fullscreen::TRIES
            );
            report_maximized(id);
            crate::looping::callback_done();
        }
    }
}

pub(crate) fn fullscreen_moving(id: WindowId, target: bool) {
    let generation = state::window(id, |window| {
        window.fullscreen = window.fullscreen.started(target);
        window.fullscreen.generation()
    });
    if let Some(generation) = generation {
        follow_up(id, generation, fullscreen::FINISH_LIMIT);
    }
}

pub(crate) fn fullscreen_settled(id: WindowId) {
    advance_fullscreen(id, Fullscreen::finished);
}

pub(crate) fn report_maximized(id: WindowId) {
    let Some(native) = state::native(id) else {
        return;
    };
    let maximized = maximized_now(&native);
    let changes = state::window(id, |window| {
        let fullscreen = match window.fullscreen.moving() {
            true => window.reported.fullscreen,
            false => fullscreen_now(&native),
        };
        let changes = (
            window.reported.maximized != maximized,
            window.reported.fullscreen != fullscreen,
        );
        window.reported.maximized = maximized;
        window.reported.fullscreen = fullscreen;
        (changes, fullscreen)
    });
    let Some(((maximized_changed, fullscreen_changed), fullscreen)) = changes else {
        return;
    };
    if fullscreen_changed {
        emit(id, ShellEvent::Fullscreen(fullscreen));
    }
    if maximized_changed {
        emit(id, ShellEvent::Maximized(maximized));
    }
}

impl Window {
    pub fn create(options: &WindowOptions) -> Result<Window, ShellError> {
        let mtm = main_thread("NSWindow.init")?;
        crate::app::ensure(mtm);
        let id = state::next_id();
        let (width, height) = options.logical_size;
        let frame = NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(width.max(1.0), height.max(1.0)),
        );
        let native = AquaWindow::new(mtm, frame, style_of(options));
        native.setTitle(&NSString::from_str(&options.title));
        if options.kind == WindowKind::Popup {
            native.setHasShadow(false);
            native.setMovable(false);
        }
        native.setAcceptsMouseMovedEvents(true);
        native.setTabbingMode(NSWindowTabbingMode::Disallowed);
        native.setMovableByWindowBackground(false);
        if options.chrome == Chrome::Custom {
            native.setTitlebarAppearsTransparent(true);
            native.setTitleVisibility(NSWindowTitleVisibility::Hidden);
        }
        if options.maximizable && options.kind == WindowKind::Normal {
            native.setCollectionBehavior(NSWindowCollectionBehavior::FullScreenPrimary);
        }
        if let Some((min_width, min_height)) = options.min_logical_size {
            native.setContentMinSize(NSSize::new(min_width, min_height));
        }
        if let Some((max_width, max_height)) = options.max_logical_size {
            native.setContentMaxSize(NSSize::new(max_width, max_height));
        }
        if options.topmost {
            native.setLevel(FLOATING_LEVEL);
        }
        native.setAppearance(appearance(options.dark).as_deref());
        if options.alpha_surface {
            native.setOpaque(false);
            native.setBackgroundColor(Some(&NSColor::clearColor()));
        }
        let view = AquaView::new(mtm, id, frame);
        native.setContentView(Some(&view));
        native.makeFirstResponder(Some(&view));
        track_pointer(&view);
        let layer = metal_layer(&view);
        layer.setContentsGravity(unsafe { kCAGravityTopLeft });
        layer.setOpaque(!options.alpha_surface);
        layer.setContentsScale(native.backingScaleFactor());
        let delegate = WindowDelegate::new(mtm, id);
        let geometry = Arc::new(Mutex::new(LayerGeometry {
            logical: (width, height),
            physical: (width.round() as u32, height.round() as u32),
            scale: 1.0,
            refresh: None,
            covered: true,
        }));
        state::insert(
            id,
            WindowState {
                native: native.clone(),
                view,
                _delegate: delegate.clone(),
                layer,
                spec: Spec {
                    chrome: options.chrome,
                    kind: options.kind,
                    titlebar_height: options.titlebar_height,
                    caption_buttons: options.caption_buttons,
                    resizable: options.resizable,
                    minimizable: options.minimizable,
                    maximizable: options.maximizable,
                    alpha_surface: options.alpha_surface,
                },
                presence: crate::model::presence::Presence::Hidden,
                reported: Reported::default(),
                regions: DragRegions::default(),
                cursor: CursorIcon::Default,
                pointer: Pointer::default(),
                raw_mouse: false,
                fullscreen: Fullscreen::default(),
                redraw_pending: true,
                geometry,
                drop: DropTarget::Disabled,
                text_client: None,
                access: None,
            },
        );
        native.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        Window { id }.set_material(options.material);
        if let Some(owner) = options.owner.and_then(state::native) {
            unsafe { owner.addChildWindow_ordered(&native, NSWindowOrderingMode::Above) };
        }
        let window = Window { id };
        match options.position {
            Some(position) => {
                let scale = native.backingScaleFactor();
                native.setFrameTopLeftPoint(point_of_physical(mtm, position, scale));
            }
            None => native.center(),
        }
        crate::chrome::configure_buttons(id);
        refresh_metrics(id);
        report_position(id);
        crate::link::window_created(id);
        if options.visible {
            window.show()?;
        }
        Ok(window)
    }

    pub fn id(self) -> WindowId {
        self.id
    }

    pub fn waker(self) -> Waker {
        Waker::installed()
    }

    pub fn scale(self) -> f64 {
        state::native(self.id).map_or(1.0, |native| backing_scale(self.id, &native))
    }

    pub fn inner_size(self) -> (u32, u32) {
        state::window(self.id, |window| window.reported.physical)
            .flatten()
            .unwrap_or((0, 0))
    }

    pub fn logical_size(self) -> (u32, u32) {
        state::window(self.id, |window| {
            let size = window.view.bounds().size;
            (size.width.round() as u32, size.height.round() as u32)
        })
        .unwrap_or((0, 0))
    }

    pub fn outer_rect(self) -> Option<(i32, i32, i32, i32)> {
        let native = state::native(self.id)?;
        let scale = native.backingScaleFactor();
        let frame = native.frame();
        let (left, top) = top_left_physical(marker(), frame, scale);
        Some((
            left,
            top,
            left + (frame.size.width * scale).round() as i32,
            top + (frame.size.height * scale).round() as i32,
        ))
    }

    pub fn monitor(self) -> Option<Monitor> {
        let screen = state::native(self.id)?.screen()?;
        Some(monitor_of(marker(), &screen))
    }

    pub fn refresh_interval(self) -> Option<Duration> {
        self.monitor().and_then(|monitor| monitor.refresh)
    }

    pub fn click_settings(self) -> ClickSettings {
        crate::prefs::click_settings()
    }

    pub fn set_title(self, title: &str) {
        if let Some(native) = state::native(self.id) {
            native.setTitle(&NSString::from_str(title));
        }
    }

    pub fn title(self) -> String {
        state::native(self.id).map_or_else(String::new, |native| native.title().to_string())
    }

    pub fn request_redraw(self) {
        state::window(self.id, |window| window.redraw_pending = true);
    }

    pub fn set_drag_regions(self, regions: &DragRegions) {
        state::window(self.id, |window| window.regions = regions.clone());
    }

    pub fn set_cursor(self, cursor: CursorIcon) {
        state::window(self.id, |window| window.cursor = cursor);
        crate::cursor::apply(self.id);
    }

    pub fn set_material(self, material: WindowMaterial) -> MaterialCapability {
        let capability = crate::capability::material_capability(material);
        let Some((native, view)) = state::window(self.id, |window| {
            (window.native.clone(), window.view.clone())
        }) else {
            return MaterialCapability::fallback(material, "window closed");
        };
        let view = &*view;

        if let WindowMaterial::Vibrancy(kind) = material {
            use aqua_protocol::shell::Vibrancy;
            let existing = native
                .contentView()
                .and_then(|root| root.downcast::<NSVisualEffectView>().ok());
            let effect = existing.unwrap_or_else(|| {
                let effect = NSVisualEffectView::initWithFrame(
                    NSVisualEffectView::alloc(marker()),
                    view.frame(),
                );
                view.removeFromSuperview();
                native.setContentView(Some(&effect));
                effect.addSubview(view);
                effect
            });
            effect.setMaterial(match kind {
                Vibrancy::UnderWindow => NSVisualEffectMaterial::UnderWindowBackground,
                Vibrancy::Sidebar => NSVisualEffectMaterial::Sidebar,
                Vibrancy::Popover => NSVisualEffectMaterial::Popover,
                Vibrancy::Menu => NSVisualEffectMaterial::Menu,
                Vibrancy::Hud => NSVisualEffectMaterial::HUDWindow,
            });
            effect.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
            view.setAutoresizingMask(
                NSAutoresizingMaskOptions::ViewWidthSizable
                    | NSAutoresizingMaskOptions::ViewHeightSizable,
            );
        } else if native
            .contentView()
            .is_some_and(|root| root.isKindOfClass(NSVisualEffectView::class()))
        {
            view.removeFromSuperview();
            native.setContentView(Some(view));
        }
        capability
    }

    pub fn set_dark(self, dark: bool) -> bool {
        match state::native(self.id) {
            Some(native) => {
                native.setAppearance(appearance(dark).as_deref());
                true
            }
            None => false,
        }
    }

    pub fn capture_keyboard(self, capture: aqua_core::KeyboardCapture) {
        if let Some(view) = state::window(self.id, |window| window.view.clone()) {
            view.ivars().capture.set(capture);
        }
    }

    pub fn set_topmost(self, topmost: bool) {
        if let Some(native) = state::native(self.id) {
            native.setLevel(match topmost {
                true => FLOATING_LEVEL,
                false => NORMAL_LEVEL,
            });
        }
    }

    pub fn set_position(self, x: i32, y: i32) {
        if let Some(native) = state::native(self.id) {
            let scale = native.backingScaleFactor();
            native.setFrameTopLeftPoint(point_of_physical(marker(), (x, y), scale));
        }
    }

    pub fn center(self) {
        if let Some(native) = state::native(self.id) {
            native.center();
        }
    }

    pub fn send_to_back(self) {
        if let Some(native) = state::native(self.id) {
            native.orderBack(None);
        }
    }

    pub fn set_raw_mouse(self, enabled: bool) {
        state::window(self.id, |window| window.raw_mouse = enabled);
    }

    pub fn set_min_logical_size(self, size: Option<(f64, f64)>) {
        if let Some(native) = state::native(self.id) {
            let (width, height) = size.unwrap_or((0.0, 0.0));
            native.setContentMinSize(NSSize::new(width, height));
        }
    }

    pub fn set_max_logical_size(self, size: Option<(f64, f64)>) {
        if let Some(native) = state::native(self.id) {
            let unbounded = f64::from(f32::MAX);
            let (width, height) = size.unwrap_or((unbounded, unbounded));
            native.setContentMaxSize(NSSize::new(width, height));
        }
    }

    pub fn set_closable(self, closable: bool) {
        let Some(native) = state::native(self.id) else {
            return;
        };
        let mut style = native.styleMask();
        style.set(NSWindowStyleMask::Closable, closable);
        native.setStyleMask(style);
        crate::chrome::configure_buttons(self.id);
    }

    pub fn is_closable(self) -> bool {
        state::native(self.id)
            .is_some_and(|native| native.styleMask().contains(NSWindowStyleMask::Closable))
    }

    pub fn is_topmost(self) -> bool {
        state::native(self.id).is_some_and(|native| native.level() == FLOATING_LEVEL)
    }

    pub fn set_logical_size(self, width: f64, height: f64) -> Result<(), Unsupported> {
        let Some(native) = state::native(self.id) else {
            return Ok(());
        };
        match native.styleMask().contains(NSWindowStyleMask::FullScreen) {
            true => Err(Unsupported::FullscreenSize),
            false => {
                native.setContentSize(NSSize::new(width.max(1.0), height.max(1.0)));
                Ok(())
            }
        }
    }

    fn spec(self) -> Option<Spec> {
        state::window(self.id, |window| window.spec)
    }

    pub fn minimize(self) -> Result<(), Unsupported> {
        match (self.spec(), state::native(self.id)) {
            (Some(spec), Some(_)) if !spec.minimizable => Err(Unsupported::Minimize),
            (_, Some(native)) => {
                native.miniaturize(None);
                Ok(())
            }
            (_, None) => Ok(()),
        }
    }

    pub fn restore_minimized(self) {
        if let Some(native) = state::native(self.id) {
            native.deminiaturize(None);
        }
    }

    pub fn toggle_maximize(self) -> Result<(), Unsupported> {
        match (self.spec(), state::native(self.id)) {
            (Some(spec), Some(_)) if !spec.maximizable => Err(Unsupported::Maximize),
            (_, Some(native)) => {
                native.zoom(None);
                Ok(())
            }
            (_, None) => Ok(()),
        }
    }

    pub fn set_fullscreen(self, fullscreen: bool) -> Result<(), Unsupported> {
        let Some(native) = state::native(self.id) else {
            return Ok(());
        };
        if fullscreen_now(&native) != fullscreen && !native.isVisible() {
            return Err(Unsupported::HiddenFullscreen);
        }
        let behavior = native.collectionBehavior();
        let joins = NSWindowCollectionBehavior::FullScreenPrimary
            | NSWindowCollectionBehavior::FullScreenAuxiliary;
        if fullscreen && !behavior.intersects(joins) {
            native.setCollectionBehavior(behavior | NSWindowCollectionBehavior::FullScreenPrimary);
        }
        advance_fullscreen(self.id, |state, now| state.request(fullscreen, now));
        Ok(())
    }

    pub fn is_maximized(self) -> bool {
        state::native(self.id).is_some_and(|native| maximized_now(&native))
    }

    pub fn is_fullscreen(self) -> bool {
        state::native(self.id).is_some_and(|native| fullscreen_now(&native))
    }

    pub fn is_foreground(self) -> bool {
        state::native(self.id)
            .is_some_and(|native| native.isKeyWindow() && crate::app::shared(marker()).isActive())
    }

    pub fn is_visible(self) -> bool {
        state::window(self.id, |window| {
            matches!(
                window.presence,
                crate::model::presence::Presence::Visible(_)
            )
        })
        .unwrap_or(false)
    }

    pub fn is_covered(self) -> bool {
        state::window(self.id, |window| window.presence.covered()).unwrap_or(true)
    }

    pub fn has_alpha_surface(self) -> bool {
        self.spec().is_some_and(|spec| spec.alpha_surface)
    }

    pub fn activate(self) -> Result<(), Unsupported> {
        let Some(native) = state::native(self.id) else {
            return Ok(());
        };
        let app = crate::app::shared(marker());
        let was_active = app.isActive();
        if !was_active {
            app.activate();
        }
        native.makeKeyAndOrderFront(None);
        match was_active {
            true => Ok(()),
            false => Err(Unsupported::Activation),
        }
    }

    pub fn engaged() -> Option<Window> {
        let app = crate::app::shared(MainThreadMarker::new()?);
        let key = app.keyWindow().or_else(|| app.mainWindow())?;
        state::window_ids()
            .into_iter()
            .find(|id| {
                state::native(*id).is_some_and(|native| {
                    Retained::as_ptr(&native).cast::<c_void>()
                        == Retained::as_ptr(&key).cast::<c_void>()
                })
            })
            .map(|id| Window { id })
    }

    pub fn show(self) -> Result<(), ShellError> {
        let Some(native) = state::native(self.id) else {
            return Err(ShellError::AppKit(
                "NSWindow.makeKeyAndOrderFront",
                format!("window {:?} was destroyed", self.id),
            ));
        };
        if self
            .spec()
            .is_some_and(|spec| spec.kind == WindowKind::Popup)
        {
            native.orderFront(None);
        } else {
            native.makeKeyAndOrderFront(None);
        }
        state::change_presence(self.id, Change::Shown(occlusion_of(&native)));
        crate::chrome::place_buttons(self.id);
        Ok(())
    }

    pub fn hide(self) {
        if let Some(native) = state::native(self.id) {
            native.orderOut(None);
            state::change_presence(self.id, Change::Hidden);
        }
    }

    pub fn destroy(self) {
        let Some((window, remaining)) = state::remove(self.id) else {
            return;
        };
        window.native.setDelegate(None);
        if let Some(owner) = window.native.parentWindow() {
            owner.removeChildWindow(&window.native);
        }
        window.native.orderOut(None);
        window.native.close();
        crate::input::text::hold_secure_input(self.id, false);
        crate::cursor::reset();
        emit(self.id, ShellEvent::Destroyed);
        if remaining == 0 {
            crate::looping::quit();
        }
    }

    pub fn enable_file_drop(self) {
        let view = state::window(self.id, |window| {
            window.drop = std::mem::take(&mut window.drop).enabled();
            window.view.clone()
        });
        if let Some(view) = view {
            let types = NSArray::from_slice(&[unsafe { NSPasteboardTypeFileURL }]);
            view.registerForDraggedTypes(&types);
        }
    }

    pub fn layer_lease(self) -> Option<LayerLease> {
        state::window(self.id, |window| {
            LayerLease::new(self.id, window.layer.clone(), window.geometry.clone())
        })
    }

    pub fn view_pointer(self) -> Option<NonNull<c_void>> {
        state::window(self.id, |window| {
            NonNull::from(&*window.view).cast::<c_void>()
        })
    }

    pub fn chrome(self) -> Option<Chrome> {
        self.spec().map(|spec| spec.chrome)
    }

    pub fn set_text_input_client(self, client: Option<Box<dyn TextInputClient>>) {
        state::window(self.id, |window| {
            window.text_client =
                client.map(|client| std::rc::Rc::new(std::cell::RefCell::new(client)))
        });
    }

    pub fn view_on_screen(self) -> Option<ScreenRect> {
        let (native, view) = state::window(self.id, |window| {
            (window.native.clone(), window.view.clone())
        })?;
        let in_window = view.convertRect_toView(view.bounds(), None);
        let on_screen = native.convertRectToScreen(in_window);
        Some(ScreenRect {
            x: on_screen.origin.x,
            y: on_screen.origin.y,
            width: on_screen.size.width,
            height: on_screen.size.height,
        })
    }

    pub fn discard_marked_text(self) {
        let view = state::window(self.id, |window| window.view.clone());
        if let Some(context) = view.and_then(|view| view.inputContext()) {
            context.discardMarkedText();
        }
    }

    pub fn set_secure_input(self, secure: bool) {
        let view = state::window(self.id, |window| window.view.clone());
        if let Some(context) = view.and_then(|view| view.inputContext()) {
            crate::input::text::restrict_input_sources(&context, secure);
        }
        crate::input::text::hold_secure_input(self.id, secure);
    }

    pub fn invalidate_character_coordinates(self) {
        let view = state::window(self.id, |window| window.view.clone());
        if let Some(context) = view.and_then(|view| view.inputContext()) {
            context.invalidateCharacterCoordinates();
        }
    }

    pub fn set_access_hooks(self, hooks: Option<Box<dyn AccessHooks>>) {
        state::window(self.id, |window| {
            window.access = hooks.map(|hooks| std::rc::Rc::new(std::cell::RefCell::new(hooks)))
        });
    }
}
