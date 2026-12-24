use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aqua_core::{ClickSettings, CursorIcon};
use aqua_protocol::{DragRegions, MaterialCapability, WindowId, WindowMaterial};
use aqua_shell::{ShellError, ShellEvent, WindowOptions};
use aqua_shell_apple::lease::{self, LayerGeometry, LayerLease};
use aqua_shell_apple::looping::{emit, Waker};
use objc2::rc::Retained;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{MainThreadMarker, NSString};
use objc2_quartz_core::CAMetalLayer;
use objc2_ui_kit::{UIDevice, UIScreen, UITextInputDelegate};

use crate::access::AccessHooks;
use crate::controller::AquaViewController;
use crate::model::display::RefreshRate;
use crate::model::scenes::Command;
use crate::state::{self, Reported, WindowState};
use crate::text::client::TextInputClient;
use crate::text::view::AquaTextView;
use crate::unsupported::Unsupported;
use crate::view::AquaView;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Window {
    id: WindowId,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Monitor {
    pub name: Option<String>,
    pub bounds: (i32, i32, i32, i32),
    pub work_area: (i32, i32, i32, i32),
    pub scale: f64,
    pub refresh: Option<Duration>,
}

pub(crate) fn marker() -> MainThreadMarker {
    MainThreadMarker::new().expect("invariant: UIKit is used on the main thread")
}

#[expect(
    deprecated,
    reason = "windows are built before a scene connects, when only the main screen exists"
)]
fn screen() -> Retained<UIScreen> {
    match state::scene() {
        Some(connected) => connected.scene.screen(),
        None => UIScreen::mainScreen(marker()),
    }
}

fn screen_of(id: WindowId) -> Retained<UIScreen> {
    state::window(id, |window| {
        window
            .native
            .as_ref()
            .and_then(|native| native.windowScene())
    })
    .flatten()
    .map_or_else(screen, |scene| scene.screen())
}

#[expect(
    deprecated,
    reason = "the main screen is the only way UIKit names the device's own display"
)]
fn built_in(screen: &UIScreen) -> bool {
    *screen == *UIScreen::mainScreen(marker())
}

fn refresh_of(screen: &UIScreen) -> Option<Duration> {
    RefreshRate::reported(screen.maximumFramesPerSecond()).map(RefreshRate::interval)
}

pub(crate) fn pace(id: WindowId, link: &objc2_quartz_core::CADisplayLink) {
    if objc2::available!(ios = 15.0)
        && let Some(rate) = RefreshRate::reported(screen_of(id).maximumFramesPerSecond())
    {
        let range = rate.interactive();
        link.setPreferredFrameRateRange(objc2_quartz_core::CAFrameRateRange {
            minimum: *range.start(),
            maximum: *range.end(),
            preferred: *range.end(),
        });
    }
}

fn physical(size: CGSize, scale: f64) -> (u32, u32) {
    (
        (size.width * scale).round().max(1.0) as u32,
        (size.height * scale).round().max(1.0) as u32,
    )
}

pub(crate) fn refresh_metrics(id: WindowId) {
    let Some((view, layer, reported, geometry)) = state::window(id, |window| {
        (
            window.view.clone(),
            window.layer.clone(),
            window.reported,
            window.geometry.clone(),
        )
    }) else {
        return;
    };
    let screen = screen_of(id);
    let scale = screen.nativeScale();
    let size = view.bounds().size;
    let physical = physical(size, scale);
    layer.setContentsScale(scale);
    lease::update(&geometry, |geometry| {
        geometry.logical = (size.width, size.height);
        geometry.physical = physical;
        geometry.scale = scale;
        geometry.refresh = refresh_of(&screen);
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
}

impl Window {
    pub fn create(options: &WindowOptions) -> Result<Window, ShellError> {
        let mtm = MainThreadMarker::new().ok_or_else(|| {
            ShellError::UIKit("UIView.init", "UIKit views live on the main thread".into())
        })?;
        let id = state::next_id();
        let screen = screen();
        let frame = CGRect::new(CGPoint::new(0.0, 0.0), screen.bounds().size);
        let view = AquaView::new(mtm, id, frame);
        view.setMultipleTouchEnabled(true);
        view.attach_pointer_input();
        let layer = view
            .layer()
            .downcast::<CAMetalLayer>()
            .expect("invariant: AquaView backs itself with a CAMetalLayer");
        layer.setOpaque(true);
        layer.setContentsScale(screen.nativeScale());
        let text_view = AquaTextView::new(mtm, id);
        view.addSubview(&text_view);
        let controller = AquaViewController::new(mtm, id, &view);
        let geometry = Arc::new(Mutex::new(LayerGeometry {
            logical: (frame.size.width, frame.size.height),
            physical: physical(frame.size, screen.nativeScale()),
            scale: screen.nativeScale(),
            refresh: refresh_of(&screen),
            covered: true,
        }));
        state::insert(
            id,
            WindowState {
                title: options.title.clone(),
                dark: options.dark,
                view,
                controller,
                native: None,
                layer,
                reported: Reported::default(),
                redraw_pending: true,
                geometry,
                text_view,
                text_client: None,
                access: None,
            },
        );
        refresh_metrics(id);
        Ok(Window { id })
    }

    pub fn id(self) -> WindowId {
        self.id
    }

    pub fn waker(self) -> Waker {
        Waker::installed()
    }

    pub fn scale(self) -> f64 {
        state::window(self.id, |window| window.reported.scale)
            .flatten()
            .unwrap_or(1.0)
    }

    pub fn inner_size(self) -> (u32, u32) {
        state::window(self.id, |window| window.reported.physical)
            .flatten()
            .unwrap_or((0, 0))
    }

    pub fn monitor(self) -> Option<Monitor> {
        let screen = screen_of(self.id);
        let scale = screen.nativeScale();
        let (width, height) = physical(screen.bounds().size, scale);
        let bounds = (0, 0, width as i32, height as i32);
        let name = built_in(&screen).then(|| {
            let model = UIDevice::currentDevice(marker()).model();
            format!("{model} display")
        });
        Some(Monitor {
            name,
            bounds,
            work_area: bounds,
            scale,
            refresh: refresh_of(&screen),
        })
    }

    pub fn refresh_interval(self) -> Option<Duration> {
        refresh_of(&screen_of(self.id))
    }

    pub fn click_settings(self) -> ClickSettings {
        crate::prefs::click_settings()
    }

    pub fn set_title(self, title: &str) {
        let scene = state::window(self.id, |window| {
            window.title = title.to_owned();
            window
                .native
                .as_ref()
                .and_then(|native| native.windowScene())
        });
        if let Some(scene) = scene.flatten() {
            scene.setTitle(Some(&NSString::from_str(title)));
        }
    }

    pub fn title(self) -> String {
        state::window(self.id, |window| window.title.clone()).unwrap_or_default()
    }

    pub fn request_redraw(self) {
        state::window(self.id, |window| window.redraw_pending = true);
    }

    pub fn set_drag_regions(self, _regions: &DragRegions) {}

    pub fn set_cursor(self, cursor: CursorIcon) {
        if let Some(view) = state::window(self.id, |window| window.view.clone()) {
            view.set_pointer_shape(crate::model::cursor::shape(cursor));
        }
    }

    pub fn set_material(self, material: WindowMaterial) -> MaterialCapability {
        crate::capability::material_capability(material)
    }

    pub fn capture_keyboard(self, capture: aqua_core::KeyboardCapture) {
        crate::input::keyboard::capture(self.id, capture);
    }

    pub fn set_dark(self, dark: bool) -> bool {
        let Some((controller, native)) = state::window(self.id, |window| {
            window.dark = dark;
            (window.controller.clone(), window.native.clone())
        }) else {
            return false;
        };
        if let Some(native) = native {
            native.setOverrideUserInterfaceStyle(crate::scene::style(dark));
        }
        controller.setNeedsStatusBarAppearanceUpdate();
        true
    }

    pub fn is_maximized(self) -> bool {
        true
    }

    pub fn is_foreground(self) -> bool {
        state::scene_of(self.id).is_some_and(|connected| connected.foreground)
    }

    pub fn show(self) -> Result<(), ShellError> {
        if let Some(command) = state::scenes(|scenes| scenes.shown(self.id)) {
            crate::multi::run(command);
        }
        for link in state::take_links() {
            emit(self.id, ShellEvent::OpenUrl(link));
        }
        Ok(())
    }

    pub fn hide(self) {
        let native = state::window(self.id, |window| window.native.take());
        if let Some(native) = native.flatten() {
            native.setHidden(true);
            native.setRootViewController(None);
        }
        self.withdraw();
    }

    fn withdraw(self) {
        if let Some(command) = state::scenes(|scenes| scenes.withdrawn(self.id)) {
            crate::multi::run(command);
        }
    }

    pub fn can_activate(self) -> bool {
        state::scenes(|scenes| scenes.activation(self.id)).is_some()
    }

    pub fn activate(self) -> Result<(), Unsupported> {
        let session =
            state::scenes(|scenes| scenes.activation(self.id)).ok_or(Unsupported::Activation)?;
        crate::multi::run(Command::Reactivate(session));
        Ok(())
    }

    pub fn destroy(self) {
        crate::insets::forget(self.id);
        if let Some(window) = state::remove(self.id) {
            crate::input::pointer::stop_coasting(&window.view);
            if let Some(native) = window.native {
                native.setHidden(true);
                native.setRootViewController(None);
            }
            self.withdraw();
            emit(self.id, ShellEvent::Destroyed);
        }
    }

    pub fn enable_file_drop(self) {
        if let Some(view) = state::window(self.id, |window| window.view.clone()) {
            view.enable_file_drop();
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

    pub fn set_text_input_client(self, client: Option<Box<dyn TextInputClient>>) {
        let Some((view, text_view, editing)) = state::window(self.id, |window| {
            window.text_client =
                client.map(|client| std::rc::Rc::new(std::cell::RefCell::new(client)));
            (
                window.view.clone(),
                window.text_view.clone(),
                window.text_client.is_some(),
            )
        }) else {
            return;
        };
        match editing {
            true => {
                text_view.begin();
            }
            false => {
                text_view.finish();
                if text_view.isFirstResponder() {
                    view.becomeFirstResponder();
                }
            }
        }
    }

    pub fn text_moved(self) {
        if let Some(text_view) = state::window(self.id, |window| window.text_view.clone()) {
            text_view.place();
        }
    }

    pub fn text_traits_changed(self) {
        if let Some(text_view) = state::window(self.id, |window| window.text_view.clone()) {
            text_view.reloadInputViews();
        }
    }

    pub fn text_changed(self) {
        let Some(text_view) = state::window(self.id, |window| window.text_view.clone()) else {
            return;
        };
        text_view.place();
        text_view.tell_delegate(|delegate, input| {
            delegate.textWillChange(Some(input));
            delegate.textDidChange(Some(input));
            delegate.selectionWillChange(Some(input));
            delegate.selectionDidChange(Some(input));
        });
    }

    pub fn selection_changed(self) {
        let Some(text_view) = state::window(self.id, |window| window.text_view.clone()) else {
            return;
        };
        text_view.place();
        text_view.tell_delegate(|delegate, input| {
            delegate.selectionWillChange(Some(input));
            delegate.selectionDidChange(Some(input));
        });
    }

    pub fn show_edit_menu(self, at: aqua_core::Point, menu: aqua_core::EditMenu) {
        if let Some(view) = state::window(self.id, |window| window.view.clone()) {
            view.show_edit_menu(at, menu);
        }
    }

    pub fn set_access_hooks(self, hooks: Option<std::rc::Rc<dyn AccessHooks>>) {
        state::window(self.id, |window| window.access = hooks);
    }
}

pub(crate) fn keyboard_hidden(id: WindowId) {
    let left = state::window(id, |window| {
        window.text_client.is_some() && !window.text_view.isFirstResponder()
    });
    if left == Some(true) {
        emit(id, ShellEvent::TextDismissed);
    }
}

pub(crate) fn select_text(id: WindowId) {
    if let Some(text_view) = state::window(id, |window| window.text_view.clone()) {
        text_view.select_everything();
    }
}

pub(crate) fn resumed(id: WindowId) {
    let editing = state::window(id, |window| {
        window
            .text_client
            .is_some()
            .then(|| window.text_view.clone())
    });
    if let Some(text_view) = editing.flatten() {
        text_view.begin();
    }
}
