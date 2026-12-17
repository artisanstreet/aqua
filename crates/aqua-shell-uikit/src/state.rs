use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use aqua_protocol::{Posture, ViewInsets, WindowId};
use aqua_shell::ShellEvent;
use aqua_shell_apple::lease::{self, LayerGeometry};
use aqua_shell_apple::looping::emit;
use objc2::rc::Retained;
use objc2_quartz_core::CAMetalLayer;
use objc2_ui_kit::{UIUserInterfaceStyle, UIWindow, UIWindowScene};

use crate::access::AccessHooks;
use crate::controller::AquaViewController;
use crate::text::client::TextInputClient;
use crate::text::view::AquaTextView;
use crate::view::AquaView;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Reported {
    pub scale: Option<f64>,
    pub physical: Option<(u32, u32)>,
    pub insets: ViewInsets,
    pub posture: Posture,
}

pub(crate) type SharedClient = Rc<RefCell<Box<dyn TextInputClient>>>;
pub(crate) type SharedAccess = Rc<dyn AccessHooks>;

pub(crate) struct WindowState {
    pub title: String,
    pub dark: bool,
    pub view: Retained<AquaView>,
    pub controller: Retained<AquaViewController>,
    pub native: Option<Retained<UIWindow>>,
    pub layer: Retained<CAMetalLayer>,
    pub reported: Reported,
    pub redraw_pending: bool,
    pub geometry: Arc<Mutex<LayerGeometry>>,
    pub text_view: Retained<AquaTextView>,
    pub text_client: Option<SharedClient>,
    pub access: Option<SharedAccess>,
}

#[derive(Clone)]
pub(crate) struct Connected {
    pub scene: Retained<UIWindowScene>,
    pub foreground: bool,
}

struct Registry {
    windows: BTreeMap<WindowId, WindowState>,
    next: u64,
    scene: Option<Connected>,
    links: Vec<String>,
}

thread_local! {
    static REGISTRY: RefCell<Registry> = const {
        RefCell::new(Registry { windows: BTreeMap::new(), next: 1, scene: None, links: Vec::new() })
    };
}

pub(crate) fn next_id() -> WindowId {
    REGISTRY.with_borrow_mut(|registry| {
        let id =
            WindowId::new(registry.next).expect("invariant: window ids start at one and only grow");
        registry.next += 1;
        id
    })
}

pub(crate) fn insert(id: WindowId, window: WindowState) {
    REGISTRY.with_borrow_mut(|registry| {
        let previous = registry.windows.insert(id, window);
        assert!(
            previous.is_none(),
            "invariant: window {id:?} is inserted once"
        );
    });
}

pub(crate) fn remove(id: WindowId) -> Option<WindowState> {
    REGISTRY.with_borrow_mut(|registry| registry.windows.remove(&id))
}

pub(crate) fn window<T>(id: WindowId, read: impl FnOnce(&mut WindowState) -> T) -> Option<T> {
    REGISTRY.with_borrow_mut(|registry| registry.windows.get_mut(&id).map(read))
}

pub(crate) fn window_ids() -> Vec<WindowId> {
    REGISTRY.with_borrow(|registry| registry.windows.keys().copied().collect())
}

pub(crate) fn front() -> Option<WindowId> {
    REGISTRY.with_borrow(|registry| registry.windows.keys().next_back().copied())
}

pub(crate) fn scene() -> Option<Connected> {
    REGISTRY.with_borrow(|registry| registry.scene.clone())
}

pub(crate) fn set_scene(scene: Option<Connected>) {
    REGISTRY.with_borrow_mut(|registry| registry.scene = scene);
}

pub(crate) fn system_style() -> Option<UIUserInterfaceStyle> {
    scene().map(|connected| unsafe { connected.scene.traitCollection().userInterfaceStyle() })
}

pub(crate) fn open_link(link: String) {
    match front() {
        Some(id) => emit(id, ShellEvent::OpenUrl(link)),
        None => REGISTRY.with_borrow_mut(|registry| registry.links.push(link)),
    }
}

pub(crate) fn take_links() -> Vec<String> {
    REGISTRY.with_borrow_mut(|registry| std::mem::take(&mut registry.links))
}

pub(crate) fn redraw_pending() -> bool {
    REGISTRY.with_borrow(|registry| {
        registry
            .windows
            .values()
            .any(|window| window.redraw_pending)
    })
}

pub(crate) fn take_redraws() -> Vec<WindowId> {
    REGISTRY.with_borrow_mut(|registry| {
        registry
            .windows
            .iter_mut()
            .filter_map(|(id, window)| std::mem::take(&mut window.redraw_pending).then_some(*id))
            .collect()
    })
}

pub(crate) fn cover(covered: bool) {
    for id in window_ids() {
        let changed = window(id, |window| {
            let mut changed = false;
            lease::update(&window.geometry, |geometry| {
                changed = geometry.covered != covered;
                geometry.covered = covered;
            });
            changed
        });
        if changed == Some(true) {
            emit(id, ShellEvent::Covered(covered));
        }
    }
}
