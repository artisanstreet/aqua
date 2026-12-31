use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::Duration;

use aqua_core::{
    Gesture, HardwareKey, InputEvent, Key, KeyChange, KeyEvent, KeyboardCapture, Modifiers,
    NamedKey, Phase, PointerButton, PointerEvent, PointerKind, ScrollPhase,
};
use aqua_gpu_webgpu::Submissions;
use aqua_graph::Extent;
use aqua_protocol::{
    AquaWindowId, ImeBackend, ImeCommand, ImeEvent, LogicalSize, ObservedWindowState, ViewInsets,
    WindowEvent,
};
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use web_sys::{
    AddEventListenerOptions, CompositionEvent, Element, Event, EventTarget, FocusEvent,
    FocusOptions, HtmlCanvasElement, HtmlElement, KeyboardEvent, MessageEvent, ResizeObserver,
    ResizeObserverBoxOptions, ResizeObserverEntry, ResizeObserverOptions, WheelEvent, Window,
};

use crate::web_access_model::TextLines;
use crate::zoom::NativeChrome;
use crate::{Application, Aqua};
use web_time::Instant as WallInstant;

mod access;
mod canvas_box;
pub(crate) mod clipboard;
pub(crate) mod console;
pub(crate) mod dialogs;
pub(crate) mod drops;
mod fonts;
mod ime;
mod insets;
mod keys;
pub(crate) mod notifications;
mod pacer;
mod pacing;
mod picker;
mod pointer;
mod prefs;
mod renderer;
pub mod switches;
mod text_control;
mod text_scale;
pub(crate) mod transfer;
mod uri_list;
mod viewport;
mod window;

pub fn install_diagnostics() {
    console::install_panic_hook();
}

use access::{DomMirror, MirrorHandle};
use canvas_box::{CanvasBox, Placement, PlacementWatch};
pub use fonts::{request_local_fonts, FontAccessFailure, LocalFontError};
use ime::{keyboard_hints, EditSession, FieldState, Refused};
use insets::{css_pixels, view_insets, Edges, Page, Typing};
use keys::{
    BrowserKey, HeldModifiers, KeyDelivery, KeyDirection, Keyboard, KeyboardPlatform, TextDelivery,
};
use pacer::Pacer;
use pacing::{Demand, Gpu, Plan, Refresh, Visibility};
use pointer::{
    click_settings, pointer_button, pointer_detail, pointer_kind, wheel_delta, BrowserPointer,
    WheelAction, WheelGestures, WheelUnit,
};
use renderer::{Renderer, Wiring};
use text_control::TextControl;
use viewport::{Measurement, Viewport, MAX_SCALE, SOFTWARE_MAX_SCALE};
use window::Surface;

pub struct BrowserApp<A: Application> {
    state: Rc<RefCell<State<A>>>,
    listeners: Vec<Listener>,
    _root_font: prefs::RootFontWatch,
    observer: Option<Observer>,
}

struct State<A> {
    browser: Window,
    canvas: HtmlCanvasElement,
    aqua: Aqua,
    app: A,
    id: AquaWindowId,
    viewport: Viewport,
    device_box: Option<Extent>,
    max_extent: u32,
    max_scale: f64,
    surface: Rc<Surface>,
    mirror: MirrorHandle,
    pacer: Rc<Pacer>,
    submissions: Arc<Submissions>,
    visibility: Visibility,
    refresh: Refresh,
    last_frame: Option<f64>,
    render_at: Option<WallInstant>,
    pointer: Option<PointerEvent>,
    keyboard: Keyboard,
    platform: KeyboardPlatform,
    canvas_box: Rc<CanvasBox>,
    pressed_pointers: Vec<i32>,
    wheel_gestures: WheelGestures,
    click_kind: PointerKind,
    _placement_watch: PlacementWatch,
    session: Rc<RefCell<EditSession>>,
    editor: Option<Editor>,
    safe_area: SafeAreaProbe,
    insets: ViewInsets,
}

struct SafeAreaProbe {
    element: HtmlElement,
    placement: Option<Placement>,
}

impl SafeAreaProbe {
    fn install(host: &HtmlElement) -> Result<Self, JsValue> {
        let document = host
            .owner_document()
            .expect("invariant: the mirror host belongs to a document");
        let element: HtmlElement = document.create_element("div")?.unchecked_into();
        element.set_attribute("aria-hidden", "true")?;
        element.set_attribute(
            "style",
            "position:fixed;left:0;top:0;width:0;height:0;visibility:hidden;pointer-events:none;padding:env(safe-area-inset-top,0px) env(safe-area-inset-right,0px) env(safe-area-inset-bottom,0px) env(safe-area-inset-left,0px)",
        )?;
        host.append_child(&element)?;
        Ok(Self {
            element,
            placement: None,
        })
    }

    fn measure(&self, browser: &Window) -> Result<Edges, JsValue> {
        let style = browser
            .get_computed_style(&self.element)?
            .ok_or_else(|| JsValue::from_str("the safe area probe has no computed style"))?;
        let edge = |name: &str| {
            let value = style.get_property_value(name)?;
            css_pixels(&value).ok_or_else(|| {
                JsValue::from_str(&format!("{name} is not a pixel length: {value:?}"))
            })
        };
        Ok(Edges {
            top: edge("padding-top")?,
            right: edge("padding-right")?,
            bottom: edge("padding-bottom")?,
            left: edge("padding-left")?,
        })
    }
}

struct Editor {
    opened: u64,
    control: TextControl,
}

struct WebIme {
    session: Rc<RefCell<EditSession>>,
}

impl ImeBackend for WebIme {
    type Error = Refused;

    fn command(&mut self, command: ImeCommand) -> Result<(), Refused> {
        self.session.borrow_mut().command(command)
    }

    fn drain(&mut self, out: &mut Vec<ImeEvent>) {
        self.session.borrow_mut().drain(out);
    }
}

fn measure_canvas(
    browser: &Window,
    canvas: &HtmlCanvasElement,
    device: Option<Extent>,
    max_extent: u32,
    max_scale: f64,
) -> Viewport {
    let rect = canvas.get_bounding_client_rect();
    let pinch = browser
        .visual_viewport()
        .map_or(1.0, |visual| visual.scale());
    Viewport::fit(Measurement {
        css: LogicalSize::new(rect.width(), rect.height()),
        ratio: browser.device_pixel_ratio(),
        pinch,
        device,
        max_extent,
        max_scale,
    })
}

fn page_visibility(browser: &Window) -> Visibility {
    match browser.document().is_some_and(|document| document.hidden()) {
        true => Visibility::Hidden,
        false => Visibility::Shown,
    }
}

impl<A: Application> State<A> {
    fn follow_visibility(&mut self) {
        let visibility = page_visibility(&self.browser);
        if visibility == self.visibility {
            return;
        }
        self.visibility = visibility;
        self.last_frame = None;
        self.aqua.dispatch_window_event(
            &mut self.app,
            self.id,
            &WindowEvent::Occluded(self.id, visibility == Visibility::Hidden),
        );
        if visibility == Visibility::Hidden {
            self.render_at = self.aqua.render_browser_frame(self.refresh.interval());
        }
    }

    fn remeasure(&mut self) {
        let next = measure_canvas(
            &self.browser,
            &self.canvas,
            self.device_box,
            self.max_extent,
            self.max_scale,
        );
        self.resize(next);
    }

    fn resize(&mut self, next: Viewport) {
        if next == self.viewport {
            return;
        }
        if self.viewport.scale != next.scale {
            self.aqua.dispatch_window_event(
                &mut self.app,
                self.id,
                &WindowEvent::ScaleChanged(self.id, next.scale),
            );
        }
        self.aqua.dispatch_window_event(
            &mut self.app,
            self.id,
            &WindowEvent::Resized(self.id, next.logical),
        );
        self.viewport = next;
        self.surface.viewport.set(next);
        prefs::sync_preferences(self);
    }

    fn pinch_timeout(&self) -> Option<Duration> {
        self.wheel_gestures
            .remaining_ms(|| {
                self.browser
                    .performance()
                    .expect("invariant: a browser window exposes a monotonic clock")
                    .now()
            })
            .map(|ms| Duration::from_secs_f64(ms / 1000.0))
    }

    fn service(&mut self) {
        if self.pinch_timeout() == Some(Duration::ZERO) {
            self.end_pinch();
        }
        self.mirror.expire_key();
        self.aqua.pump_inbox(&mut self.app);
        self.mirror.place_layer();
        if self.safe_area.placement != Some(self.canvas_box.placement()) {
            self.sync_insets();
        }
        self.aqua.drain_text(&mut self.app);
        let native_windows = self.aqua.dispatch_window_requests(&mut self.app);
        debug_assert!(
            native_windows.is_empty(),
            "invariant: the browser has no native window loop"
        );
        dialogs::refuse_path_dialogs(self);
    }

    fn draw(&mut self) {
        self.flush_pointer();
        let now = self.aqua.clock();
        self.aqua.advance_touches(&mut self.app, now);
        self.aqua.draw_ready(&mut self.app, now);
        if self.submissions.needs_repaint() {
            self.aqua.request_trim(self.id);
        }
        self.render_at = self.aqua.render_browser_frame(self.refresh.interval());
        self.aqua.pump_inbox(&mut self.app);
        self.bind_editor();
    }

    #[cfg(feature = "testing")]
    fn tick(&mut self) {
        self.remeasure();
        self.service();
        self.draw();
    }

    fn frame(&mut self, time: f64) {
        if let Some(previous) = self.last_frame.replace(time) {
            self.refresh.observe(Duration::from_secs_f64(
                ((time - previous) / 1000.0).max(0.0),
            ));
            if let Some(interval) = self.refresh.interval() {
                self.surface.refresh.set(Some(interval));
            }
        }
        self.service();
        if self.visibility == Visibility::Shown && !self.submissions.pending() {
            self.draw();
        }
    }

    fn demand(&self) -> Demand {
        let now = self.aqua.clock();
        let app = self
            .aqua
            .next_wake(now)
            .map(|at| at.saturating_duration_since(now));
        let render = self
            .render_at
            .map(|at| at.saturating_duration_since(WallInstant::now()));
        let pointer = self.pointer.map(|_| Duration::ZERO);
        let recovery = self.submissions.needs_repaint().then_some(Duration::ZERO);
        Demand {
            frame_in: [app, render, pointer, recovery].into_iter().flatten().min(),
            inbox: !self.aqua.inbox().is_empty(),
            service_in: self.pinch_timeout(),
            visibility: self.visibility,
            gpu: match self.submissions.pending() {
                true => Gpu::Busy,
                false => Gpu::Ready,
            },
            refresh: self.refresh.interval().unwrap_or(Duration::ZERO),
        }
    }

    fn reschedule(&mut self) {
        let plan = pacing::plan(self.demand());
        if plan != Plan::Frame {
            self.last_frame = None;
        }
        if let Err(error) = self.pacer.arm(plan) {
            web_sys::console::error_1(&error);
        }
    }

    fn flush_pointer(&mut self) {
        if let Some(moved) = self.pointer.take() {
            self.aqua
                .dispatch_input(&mut self.app, self.id, &InputEvent::PointerMove(moved));
        }
    }

    fn coalesce_pointer(&mut self, moved: PointerEvent) {
        if self
            .pointer
            .is_some_and(|pending| pending.contact != moved.contact)
        {
            self.flush_pointer();
        }
        self.pointer = Some(moved);
    }

    fn input(&mut self, input: InputEvent) -> bool {
        self.flush_pointer();
        self.aqua.dispatch_input(&mut self.app, self.id, &input)
    }

    fn pointer_event(&self, event: &web_sys::PointerEvent, kind: PointerKind) -> PointerEvent {
        PointerEvent {
            contact: contact_of(event, kind),
            kind,
            position: self
                .canvas_box
                .point(f64::from(event.client_x()), f64::from(event.client_y())),
            buttons: u8::try_from(event.buttons()).unwrap_or(u8::MAX),
            detail: pointer_detail(browser_pointer(event, kind)),
        }
    }

    fn pointer_move(&mut self, event: &web_sys::PointerEvent) {
        let pointer = self.pointer_event(event, pointer_kind(&event.pointer_type()));
        if pointer.buttons == 0 && pointer.kind == PointerKind::Mouse {
            self.coalesce_pointer(pointer);
        } else {
            self.input(InputEvent::PointerMove(pointer));
        }
    }

    fn pointer_press(&mut self, event: &web_sys::PointerEvent, phase: PointerPhase) -> bool {
        self.sync_modifiers(mouse_modifiers(event));
        self.end_pinch();
        let kind = pointer_kind(&event.pointer_type());
        let pointer = self.pointer_event(event, kind);
        let id = event.pointer_id();
        let button = pointer_button(event.button());
        match (phase, button) {
            (PointerPhase::Down, Some(button)) => {
                if self.session.borrow().is_composing() {
                    self.edit(EditSession::finish);
                }
                if !self.pressed_pointers.contains(&id) {
                    self.pressed_pointers.push(id);
                }
                if let Err(error) = self.canvas.set_pointer_capture(id) {
                    web_sys::console::error_1(&error);
                }
                if self.click_kind != kind {
                    self.click_kind = kind;
                    self.app.on_click_settings(click_settings(kind));
                }
                let handled = self.input(InputEvent::PointerDown(pointer, button));
                let touch_press = kind == PointerKind::Touch
                    && event.is_primary()
                    && button == PointerButton::Primary;
                handled || touch_press
            }
            (PointerPhase::Up, Some(button)) => {
                self.release_press(id);
                self.input(InputEvent::PointerUp(pointer, button))
            }
            (PointerPhase::Cancel, _) => {
                self.release_press(id);
                self.input(InputEvent::PointerCancel {
                    contact: pointer.contact,
                })
            }
            (PointerPhase::Down | PointerPhase::Up, None) => {
                web_sys::console::warn_2(
                    &JsValue::from_str("aqua: pointer button out of range"),
                    &JsValue::from(event.button()),
                );
                false
            }
        }
    }

    fn release_press(&mut self, id: i32) -> bool {
        let before = self.pressed_pointers.len();
        self.pressed_pointers.retain(|pressed| *pressed != id);
        self.pressed_pointers.len() != before
    }

    fn end_pinch(&mut self) {
        if let Some(at) = self.wheel_gestures.end() {
            self.input(InputEvent::Gesture {
                at,
                phase: Phase::Ended,
                gesture: Gesture::Magnify { ratio: 1.0 },
            });
        }
    }

    fn wheel(&mut self, event: &WheelEvent) -> bool {
        self.sync_modifiers(mouse_modifiers(event));
        let at = self
            .canvas_box
            .point(f64::from(event.client_x()), f64::from(event.client_y()));
        let placement = self.canvas_box.placement();
        let delta = wheel_delta(
            WheelUnit::of(event.delta_mode()),
            event.delta_x(),
            event.delta_y(),
            (placement.width as f32, placement.height as f32),
        );
        let outcome = self
            .wheel_gestures
            .wheel(delta, event.ctrl_key(), at, event.time_stamp());
        if let Some(ended) = outcome.ended {
            self.input(InputEvent::Gesture {
                at: ended,
                phase: Phase::Ended,
                gesture: Gesture::Magnify { ratio: 1.0 },
            });
        }
        let over_scroller = event.ctrl_key() && MirrorHandle::over_scroller(event);
        let handled = match outcome.action {
            WheelAction::Scroll(delta) => self.input(InputEvent::Scroll {
                source: aqua_core::ScrollSource::Wheel,
                at,
                delta,
                phase: ScrollPhase::NotReported,
            }),
            WheelAction::Magnify { phase, ratio } => self.input(InputEvent::Gesture {
                at,
                phase,
                gesture: Gesture::Magnify { ratio },
            }),
        };
        outcome.action.blocks_default(handled, over_scroller)
    }

    fn measured_insets(&self) -> Result<ViewInsets, JsValue> {
        let placement = self.canvas_box.placement();
        let root = self
            .canvas
            .owner_document()
            .and_then(|document| document.document_element())
            .ok_or_else(|| JsValue::from_str("the canvas is not in a document"))?;
        let (width, height) = (
            f64::from(root.client_width()),
            f64::from(root.client_height()),
        );
        let (visible_bottom, zoom) = self
            .browser
            .visual_viewport()
            .map_or((height, 1.0), |visual| {
                (visual.offset_top() + visual.height(), visual.scale())
            });
        let typing = match self.session.borrow().opened() {
            Some(_) => Typing::Active,
            None => Typing::Inactive,
        };
        let page = Page {
            canvas: Edges {
                top: placement.top,
                right: placement.left + placement.width,
                bottom: placement.top + placement.height,
                left: placement.left,
            },
            width,
            height,
            safe_area: self.safe_area.measure(&self.browser)?,
            visible_bottom,
            zoom,
        };
        Ok(view_insets(page, typing))
    }

    fn sync_insets(&mut self) {
        self.safe_area.placement = Some(self.canvas_box.placement());
        match self.measured_insets() {
            Ok(insets) if insets != self.insets => {
                self.insets = insets;
                self.aqua.dispatch_window_event(
                    &mut self.app,
                    self.id,
                    &WindowEvent::InsetsChanged(self.id, insets),
                );
            }
            Ok(_) => {}
            Err(error) => web_sys::console::warn_1(&error),
        }
    }

    fn bind_editor(&mut self) {
        let opened = self.session.borrow().opened();
        let Some((opened, traits)) = opened else {
            if self.editor.take().is_some() {
                self.mirror.stop_editing();
                self.sync_insets();
            }
            return;
        };
        if self
            .editor
            .as_ref()
            .is_none_or(|editor| editor.opened != opened)
        {
            self.mirror.stop_editing();
            self.editor = self.mirror.focused_control().and_then(|(node, _)| {
                let lines = match traits.multiline {
                    true => TextLines::Multiple,
                    false => TextLines::Single,
                };
                self.mirror
                    .edit(node, lines)
                    .map(|control| Editor { opened, control })
            });
            if let Some(editor) = &self.editor {
                for (name, value) in keyboard_hints(traits) {
                    if let Err(error) = editor.control.element().set_attribute(name, value) {
                        web_sys::console::warn_1(&error);
                    }
                }
            }
            self.sync_insets();
        }
        self.show_editor();
    }

    fn show_editor(&self) {
        let current = self.session.borrow().opened().map(|(opened, _)| opened);
        let Some(editor) = self
            .editor
            .as_ref()
            .filter(|editor| current == Some(editor.opened))
        else {
            return;
        };
        if let Some(field) = self.session.borrow_mut().settle() {
            self.mirror.show_field(&editor.control, &field);
        }
    }

    fn captured_key(
        &self,
        browser: &BrowserKey<'_>,
        direction: KeyDirection,
    ) -> Option<HardwareKey> {
        if self.surface.keyboard.get() == KeyboardCapture::Released
            || browser.composing
            || browser.pastes(self.platform)
        {
            return None;
        }
        Some(HardwareKey {
            usage: aqua_shell::hardware_keys::from_browser_code(browser.code)?,
            change: match (direction, browser.repeat) {
                (KeyDirection::Down, true) => KeyChange::Repeat,
                (KeyDirection::Down, false) => KeyChange::Down,
                (KeyDirection::Up, _) => KeyChange::Up,
            },
        })
    }

    fn edits_natively(&self, event: &Event) -> bool {
        let current = self.session.borrow().opened().map(|(opened, _)| opened);
        self.editor.as_ref().is_some_and(|editor| {
            current == Some(editor.opened)
                && event
                    .target()
                    .and_then(|target| target.dyn_into::<Element>().ok())
                    .is_some_and(|target| target == *editor.control.element())
        })
    }

    fn read_edit(&mut self, change: impl FnOnce(&mut EditSession, FieldState)) {
        let Some(editor) = &self.editor else {
            return;
        };
        match editor.control.field() {
            Ok(field) => change(&mut self.session.borrow_mut(), field),
            Err(error) => web_sys::console::warn_1(&error),
        }
        self.aqua.drain_ime(&mut self.app, self.id);
    }

    fn edit(&mut self, change: impl FnOnce(&mut EditSession, FieldState)) {
        self.read_edit(change);
        self.show_editor();
    }

    fn selection_changed(&mut self) {
        let focused = self
            .browser
            .document()
            .and_then(|document| document.active_element());
        let edited = self
            .editor
            .as_ref()
            .is_some_and(|editor| focused.as_ref() == Some(editor.control.element()));
        if edited && self.pressed_pointers.is_empty() {
            self.edit(EditSession::selected);
        }
    }

    fn focus_tapped_field(&self, event: &web_sys::MouseEvent) {
        if self.session.borrow().opened().is_some() {
            self.mirror
                .focus_control_at(event.client_x() as f32, event.client_y() as f32);
        }
    }

    fn sync_modifiers(&mut self, held: Modifiers) {
        if let Some(changed) = self.keyboard.modifiers_changed(held) {
            self.input(InputEvent::ModifiersChanged(changed));
        }
    }

    fn release_keys(&mut self) {
        let (modifiers, released) = self.keyboard.release_all();
        for key in released {
            self.input(InputEvent::KeyUp(key));
        }
        if let Some(modifiers) = modifiers {
            self.input(InputEvent::ModifiersChanged(modifiers));
        }
    }

    fn key_down(
        &mut self,
        event: &KeyboardEvent,
        key: KeyEvent,
        text: Option<String>,
        held: HeldModifiers,
    ) {
        let tab = matches!(key.key, Key::Named(NamedKey::Tab))
            && !key.modifiers.contains(Modifiers::CONTROL)
            && !key.modifiers.contains(Modifiers::ALT)
            && !key.modifiers.contains(Modifiers::LOGO);
        if tab
            && self
                .mirror
                .tab_leaves_app(key.modifiers.contains(Modifiers::SHIFT))
        {
            return;
        }
        let handled = self.input(InputEvent::KeyDown(key));
        let entered = match held.text_delivery(text, self.edits_natively(event)) {
            TextDelivery::KeyOnly => false,
            TextDelivery::NativeField => return,
            TextDelivery::Insert(text) => self.input(InputEvent::TextInput { text }),
        };
        if handled || entered {
            event.prevent_default();
            self.show_editor();
            if matches!(key.key, Key::Named(NamedKey::Enter) | Key::Char(' ')) {
                self.mirror.handled_key();
            }
        } else if self.mirror.dispatch_scroll_key(&key.key, key.modifiers) {
            event.prevent_default();
            self.aqua.drain_access_actions(&mut self.app, self.id);
        }
    }
}

#[cfg(feature = "testing")]
impl<A: Application + 'static> BrowserApp<A> {
    pub fn mount_for_test(
        mut aqua: Aqua,
        mut app: A,
        canvas: HtmlCanvasElement,
        title: String,
    ) -> Result<Self, JsValue> {
        let browser =
            web_sys::window().ok_or_else(|| JsValue::from_str("Aqua requires a browser window"))?;
        canvas.set_tab_index(-1);
        canvas.set_attribute("aria-hidden", "true")?;
        let max_extent = 16384;
        let viewport = measure_canvas(&browser, &canvas, None, max_extent, MAX_SCALE);
        let id = AquaWindowId::new(1).expect("invariant: the browser window id is nonzero");
        let mut observed = ObservedWindowState::new(id, title.clone(), viewport.logical);
        observed.scale_factor = viewport.scale;
        aqua.replace_clipboard(Box::new(clipboard::BrowserClipboard));
        let surface = Rc::new(Surface::new(viewport, None));
        aqua.add_native_window(
            observed,
            Rc::new(window::BrowserWindow::new(
                browser.clone(),
                canvas.clone(),
                title,
                surface.clone(),
            )),
            NativeChrome {
                min_size: None,
                max_size: None,
            },
        );
        let pacer = Pacer::new(browser.clone())?;
        let platform = keyboard_platform(&browser);
        let canvas_box = CanvasBox::new(canvas.clone());
        let placement_watch =
            PlacementWatch::install(&browser, &canvas, &canvas_box, pacer.waker())?;
        let (mirror, mirror_handle) =
            DomMirror::install(&canvas, Rc::clone(&canvas_box), aqua.inbox(), id)?;
        aqua.attach_access(id, Box::new(mirror));
        let safe_area = SafeAreaProbe::install(&mirror_handle.host())?;
        let session = Rc::new(RefCell::new(EditSession::default()));
        aqua.attach_ime(
            id,
            Box::new(WebIme {
                session: Rc::clone(&session),
            }),
        );
        app.on_scroll_physics(platform.scroll_physics());
        aqua.dispatch_start(&mut app, id);
        aqua.dispatch_window_event(&mut app, id, &WindowEvent::Resized(id, viewport.logical));
        let state = Rc::new(RefCell::new(State {
            visibility: page_visibility(&browser),
            browser,
            canvas,
            aqua,
            app,
            id,
            viewport,
            device_box: None,
            max_extent,
            max_scale: MAX_SCALE,
            surface,
            mirror: mirror_handle,
            pacer,
            submissions: Arc::default(),
            refresh: Refresh::default(),
            last_frame: None,
            render_at: None,
            pointer: None,
            keyboard: Keyboard::default(),
            platform,
            canvas_box,
            pressed_pointers: Vec::new(),
            wheel_gestures: WheelGestures::default(),
            click_kind: PointerKind::Mouse,
            _placement_watch: placement_watch,
            session,
            editor: None,
            safe_area,
            insets: ViewInsets::NONE,
        }));
        let mut listeners = input_listeners(&state)?;
        listeners.extend(clipboard::listeners(&state)?);
        listeners.extend(drops::listeners(&state)?);
        Ok(Self {
            _root_font: prefs::watch_root_font(&state)?,
            state,
            listeners,
            observer: None,
        })
    }

    pub fn tick_for_test(&self) {
        self.state.borrow_mut().tick();
    }

    pub fn with_app<R>(&self, f: impl FnOnce(&mut A, &mut Aqua, AquaWindowId) -> R) -> R {
        let mut state = self.state.borrow_mut();
        let id = state.id;
        let State { aqua, app, .. } = &mut *state;
        f(app, aqua, id)
    }
}

impl<A: Application> Drop for BrowserApp<A> {
    fn drop(&mut self) {
        self.listeners.clear();
        self.observer = None;
        let state = self.state.borrow();
        state.aqua.inbox().set_waker(None);
        if let Err(error) = state.pacer.arm(Plan::Idle) {
            web_sys::console::error_1(&error);
        }
    }
}

pub struct PreparedCanvas {
    families: aqua_fonts_system::raster::canvas::BrowserFamilies,
    browser: Window,
    canvas: HtmlCanvasElement,
    viewport: Viewport,
    renderer: Renderer,
}

const GUARANTEED_EXTENT: u32 = 8192;
const REFRESH_PROBE_FRAMES: usize = 6;

async fn probe_refresh<A: Application + 'static>(
    state: Weak<RefCell<State<A>>>,
    browser: Window,
) -> Result<(), JsValue> {
    let mut refresh = Refresh::default();
    let mut previous = None;
    for _ in 0..REFRESH_PROBE_FRAMES {
        let promise = js_sys::Promise::new(&mut |resolve, reject| {
            if let Err(error) = browser.request_animation_frame(&resolve) {
                reject
                    .call1(&JsValue::UNDEFINED, &error)
                    .expect("invariant: rejecting a new refresh probe promise succeeds");
            }
        });
        let time = wasm_bindgen_futures::JsFuture::from(promise)
            .await?
            .as_f64()
            .expect("invariant: requestAnimationFrame supplies a timestamp");
        let Some(state) = state.upgrade() else {
            break;
        };
        if let Some(previous) = previous.replace(time) {
            refresh.observe(Duration::from_secs_f64(
                ((time - previous) / 1000.0).max(0.0),
            ));
        }
        if let Some(interval) = refresh.interval() {
            let mut state = state.borrow_mut();
            state.refresh = refresh;
            state.surface.refresh.set(Some(interval));
            state.reschedule();
            break;
        }
    }
    Ok(())
}

pub async fn prepare(canvas: HtmlCanvasElement) -> Result<PreparedCanvas, JsValue> {
    prepare_canvas(canvas, None).await
}

pub async fn prepare_with_worker(
    canvas: HtmlCanvasElement,
    module: &web_sys::Url,
) -> Result<PreparedCanvas, JsValue> {
    prepare_canvas(canvas, Some(module)).await
}

async fn prepare_canvas(
    canvas: HtmlCanvasElement,
    module: Option<&web_sys::Url>,
) -> Result<PreparedCanvas, JsValue> {
    install_diagnostics();
    let browser =
        web_sys::window().ok_or_else(|| JsValue::from_str("Aqua requires a browser window"))?;
    canvas.set_tab_index(-1);
    canvas.set_attribute("aria-hidden", "true")?;
    let guaranteed = measure_canvas(&browser, &canvas, None, GUARANTEED_EXTENT, MAX_SCALE);
    let software = measure_canvas(
        &browser,
        &canvas,
        None,
        GUARANTEED_EXTENT,
        SOFTWARE_MAX_SCALE,
    );
    let renderer = Renderer::prepare(&canvas, guaranteed, software, module).await?;
    let viewport = measure_canvas(
        &browser,
        &canvas,
        None,
        renderer.max_extent(),
        renderer.max_scale(),
    );
    Ok(PreparedCanvas {
        families: fonts::permitted(&browser).await,
        browser,
        canvas,
        viewport,
        renderer,
    })
}

pub async fn run<A: Application + 'static>(
    aqua: Aqua,
    app: A,
    canvas: HtmlCanvasElement,
    title: String,
) -> Result<BrowserApp<A>, JsValue> {
    prepare(canvas).await?.run(aqua, app, title)
}

impl PreparedCanvas {
    pub fn run<A: Application + 'static>(
        self,
        mut aqua: Aqua,
        mut app: A,
        title: String,
    ) -> Result<BrowserApp<A>, JsValue> {
        let Self {
            families,
            browser,
            canvas,
            viewport,
            renderer,
        } = self;
        let refresh = Refresh::default();
        aqua.fonts().lock().set_browser_families(families);
        let id = AquaWindowId::new(1).expect("invariant: the browser window id is nonzero");
        let mut observed = ObservedWindowState::new(id, title.clone(), viewport.logical);
        observed.scale_factor = viewport.scale;
        aqua.replace_clipboard(Box::new(clipboard::BrowserClipboard));
        let surface = Rc::new(Surface::new(viewport, refresh.interval()));
        aqua.add_native_window(
            observed,
            Rc::new(window::BrowserWindow::new(
                browser.clone(),
                canvas.clone(),
                title,
                surface.clone(),
            )),
            NativeChrome {
                min_size: None,
                max_size: None,
            },
        );
        let pacer = Pacer::new(browser.clone())?;
        let platform = keyboard_platform(&browser);
        let canvas_box = CanvasBox::new(canvas.clone());
        let placement_watch =
            PlacementWatch::install(&browser, &canvas, &canvas_box, pacer.waker())?;
        let (mirror, mirror_handle) =
            DomMirror::install(&canvas, Rc::clone(&canvas_box), aqua.inbox(), id)?;
        aqua.attach_access(id, Box::new(mirror));
        let safe_area = SafeAreaProbe::install(&mirror_handle.host())?;
        let session = Rc::new(RefCell::new(EditSession::default()));
        aqua.attach_ime(
            id,
            Box::new(WebIme {
                session: Rc::clone(&session),
            }),
        );
        let initial_prefs = prefs::query(&browser);
        aqua.set_preferences(initial_prefs.clone());
        let wiring = Wiring {
            fonts: aqua.fonts().clone(),
            runs: aqua.runs().clone(),
            motion: mirror_handle.motion(),
            clear: aqua
                .config()
                .backdrop_color
                .unwrap_or(aqua_core::Oklch::BLACK),
            reduced_motion: aqua.motion_reduced(),
        };
        let max_extent = renderer.max_extent();
        let max_scale = renderer.max_scale();
        let submissions = renderer.submissions();
        let inbox = aqua.inbox();
        wiring.fonts.lock().on_browser_font_change(move || {
            inbox.post(crate::inbox::AquaUserEvent::FontsChanged(id));
        });
        let extent = viewport.physical;
        let attached = aqua.attach_render(
            id,
            Box::new(move |context| Box::new(move || Ok(renderer.frames(extent, wiring, context)))),
            refresh.interval().unwrap_or(Duration::ZERO),
        );
        if !attached {
            return Err(JsValue::from_str(
                "Aqua could not attach the browser renderer",
            ));
        }
        app.on_scroll_physics(platform.scroll_physics());
        aqua.dispatch_start(&mut app, id);
        aqua.dispatch_window_event(&mut app, id, &WindowEvent::Resized(id, viewport.logical));
        aqua.dispatch_window_event(
            &mut app,
            id,
            &WindowEvent::PreferencesChanged(id, initial_prefs),
        );
        aqua.inbox().set_waker(Some(pacer.waker()));
        submissions.set_waker(pacer.waker());
        let state = Rc::new(RefCell::new(State {
            browser,
            canvas,
            aqua,
            app,
            id,
            viewport,
            device_box: None,
            max_extent,
            max_scale,
            surface,
            mirror: mirror_handle,
            pacer: pacer.clone(),
            submissions,
            visibility: Visibility::Shown,
            refresh,
            last_frame: None,
            render_at: None,
            pointer: None,
            keyboard: Keyboard::default(),
            platform,
            canvas_box,
            pressed_pointers: Vec::new(),
            wheel_gestures: WheelGestures::default(),
            click_kind: PointerKind::Mouse,
            _placement_watch: placement_watch,
            session,
            editor: None,
            safe_area,
            insets: ViewInsets::NONE,
        }));
        let mut listeners = input_listeners(&state)?;
        listeners.extend(prefs::listeners(&state)?);
        listeners.extend(clipboard::listeners(&state)?);
        listeners.extend(drops::listeners(&state)?);
        listeners.push(visibility_listener(&state)?);
        listeners.push(fullscreen_listener(&state)?);
        state.borrow_mut().follow_visibility();
        let observer = Observer::install(&state)?;
        install_pacing(&state, &pacer);
        let probe = probe_refresh(Rc::downgrade(&state), state.borrow().browser.clone());
        wasm_bindgen_futures::spawn_local(async move {
            if let Err(error) = probe.await {
                web_sys::console::error_1(&error);
            }
        });
        state.borrow_mut().reschedule();
        Ok(BrowserApp {
            _root_font: prefs::watch_root_font(&state)?,
            state,
            listeners,
            observer: Some(observer),
        })
    }
}

fn install_pacing<A: Application + 'static>(state: &Rc<RefCell<State<A>>>, pacer: &Pacer) {
    let weak = Rc::downgrade(state);
    let frame = Closure::new(move |time: f64| {
        if let Some(state) = weak.upgrade() {
            let mut state = state.borrow_mut();
            state.pacer.fired();
            state.frame(time);
            state.reschedule();
        }
    });
    let weak = Rc::downgrade(state);
    let timer = Closure::new(move || {
        if let Some(state) = weak.upgrade() {
            let mut state = state.borrow_mut();
            state.pacer.fired();
            state.service();
            state.reschedule();
        }
    });
    let weak = Rc::downgrade(state);
    let task = Closure::new(move |event: MessageEvent| {
        let token = event.data().as_f64().map_or(0, |token| token as u64);
        if let Some(state) = weak.upgrade() {
            let mut state = state.borrow_mut();
            if state.pacer.accepts(token) {
                state.service();
                state.reschedule();
            }
        }
    });
    pacer.install(frame, timer, task);
}

fn fullscreen_listener<A: Application + 'static>(
    state: &Rc<RefCell<State<A>>>,
) -> Result<Listener, JsValue> {
    let document = state
        .borrow()
        .browser
        .document()
        .ok_or_else(|| JsValue::from_str("Aqua requires a browser document"))?;
    Listener::install(
        &document,
        "fullscreenchange",
        state,
        |state, _event: Event| {
            let fullscreen = state
                .browser
                .document()
                .is_some_and(|document| document.fullscreen_element().is_some());
            let id = state.id;
            state.aqua.dispatch_window_event(
                &mut state.app,
                id,
                &WindowEvent::Fullscreen(id, fullscreen),
            );
        },
    )
}

fn visibility_listener<A: Application + 'static>(
    state: &Rc<RefCell<State<A>>>,
) -> Result<Listener, JsValue> {
    let document = state
        .borrow()
        .browser
        .document()
        .ok_or_else(|| JsValue::from_str("Aqua requires a browser document"))?;
    Listener::install(
        &document,
        "visibilitychange",
        state,
        |state, _event: Event| state.follow_visibility(),
    )
}

struct Observer {
    observer: ResizeObserver,
    _callback: Closure<dyn FnMut(js_sys::Array)>,
}

fn device_box(entry: &ResizeObserverEntry) -> Option<Extent> {
    let sizes = entry.device_pixel_content_box_size();
    if sizes.is_undefined() || sizes.length() == 0 {
        return None;
    }
    let size = sizes
        .get(0)
        .dyn_into::<web_sys::ResizeObserverSize>()
        .expect("invariant: devicePixelContentBoxSize carries ResizeObserverSize values");
    Some(Extent::new(
        size.inline_size().round() as u32,
        size.block_size().round() as u32,
    ))
}

fn device_pixel_boxes() -> Result<bool, JsValue> {
    let entry = js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("ResizeObserverEntry"))?;
    let prototype = js_sys::Reflect::get(&entry, &JsValue::from_str("prototype"))?;
    js_sys::Reflect::has(&prototype, &JsValue::from_str("devicePixelContentBoxSize"))
}

impl Observer {
    fn install<A: Application + 'static>(state: &Rc<RefCell<State<A>>>) -> Result<Self, JsValue> {
        let weak = Rc::downgrade(state);
        let callback: Closure<dyn FnMut(js_sys::Array)> =
            Closure::new(move |entries: js_sys::Array| {
                let Some(state) = weak.upgrade() else {
                    return;
                };
                let entry = entries
                    .get(0)
                    .dyn_into::<ResizeObserverEntry>()
                    .expect("invariant: a resize observation carries the canvas entry");
                let mut state = state.borrow_mut();
                state.device_box = device_box(&entry);
                state.remeasure();
                state.reschedule();
            });
        let observer = ResizeObserver::new(callback.as_ref().unchecked_ref())?;
        let canvas = state.borrow().canvas.clone();
        let options = ResizeObserverOptions::new();
        options.set_box(match device_pixel_boxes()? {
            true => ResizeObserverBoxOptions::DevicePixelContentBox,
            false => ResizeObserverBoxOptions::ContentBox,
        });
        observer.observe_with_options(canvas.as_ref(), &options);
        Ok(Self {
            observer,
            _callback: callback,
        })
    }
}

impl Drop for Observer {
    fn drop(&mut self) {
        self.observer.disconnect();
    }
}

fn js_error(error: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&error.to_string())
}

#[derive(Clone, Copy)]
enum EventPhase {
    Capture,
    Bubble,
}

struct Listener {
    target: EventTarget,
    phase: EventPhase,
    event: &'static str,
    handler: Closure<dyn FnMut(Event)>,
}

#[derive(Clone, Copy)]
enum Blocking {
    Cancelable,
    Passive,
}

impl Listener {
    fn install<A: Application + 'static, E: JsCast + 'static>(
        target: &EventTarget,
        event: &'static str,
        state: &Rc<RefCell<State<A>>>,
        receive: impl FnMut(&mut State<A>, E) + 'static,
    ) -> Result<Self, JsValue> {
        Self::install_with(target, event, Blocking::Cancelable, state, receive)
    }

    fn install_with<A: Application + 'static, E: JsCast + 'static>(
        target: &EventTarget,
        event: &'static str,
        blocking: Blocking,
        state: &Rc<RefCell<State<A>>>,
        mut receive: impl FnMut(&mut State<A>, E) + 'static,
    ) -> Result<Self, JsValue> {
        let weak: Weak<_> = Rc::downgrade(state);
        let handler: Closure<dyn FnMut(Event)> = Closure::new(move |event: Event| {
            if let (Some(state), Ok(event)) = (weak.upgrade(), event.dyn_into::<E>())
                && let Ok(mut state) = state.try_borrow_mut()
            {
                receive(&mut state, event);
                state.reschedule();
            }
        });
        Self::register(target, event, EventPhase::Bubble, blocking, handler)
    }

    fn register(
        target: &EventTarget,
        event: &'static str,
        phase: EventPhase,
        blocking: Blocking,
        handler: Closure<dyn FnMut(Event)>,
    ) -> Result<Self, JsValue> {
        let options = AddEventListenerOptions::new();
        options.set_capture(matches!(phase, EventPhase::Capture));
        options.set_passive(matches!(blocking, Blocking::Passive));
        target.add_event_listener_with_callback_and_add_event_listener_options(
            event,
            handler.as_ref().unchecked_ref(),
            &options,
        )?;
        Ok(Self {
            target: target.clone(),
            event,
            phase,
            handler,
        })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        if let Err(error) = self.target.remove_event_listener_with_callback_and_bool(
            self.event,
            self.handler.as_ref().unchecked_ref(),
            matches!(self.phase, EventPhase::Capture),
        ) {
            web_sys::console::error_1(&error);
        }
    }
}

fn input_listeners<A: Application + 'static>(
    state: &Rc<RefCell<State<A>>>,
) -> Result<Vec<Listener>, JsValue> {
    let host = state.borrow().mirror.host();
    let target = host.clone().unchecked_into::<EventTarget>();
    let mut listeners = Vec::new();
    let canvas = state.borrow().canvas.clone();
    let style = canvas.style();
    for (property, value) in UNMANAGED_GESTURES {
        style.set_property(property, value)?;
    }
    for (name, phase) in [
        ("pointerdown", PointerPhase::Down),
        ("pointerup", PointerPhase::Up),
        ("pointercancel", PointerPhase::Cancel),
    ] {
        let host_for_pointer = host.clone();
        listeners.push(Listener::install(
            &target,
            name,
            state,
            move |state, event: web_sys::PointerEvent| {
                let handled = state.pointer_press(&event, phase);
                if matches!(phase, PointerPhase::Down) {
                    if event.is_primary() {
                        state.mirror.begin_pointer();
                    }
                    let active_in_host = state
                        .browser
                        .document()
                        .and_then(|document| document.active_element())
                        .is_some_and(|active| host_for_pointer.contains(Some(active.as_ref())));
                    if !active_in_host {
                        let options = FocusOptions::new();
                        options.set_prevent_scroll(true);
                        if let Err(error) = state.canvas.focus_with_options(&options) {
                            web_sys::console::error_1(&error);
                        }
                    }
                } else if matches!(phase, PointerPhase::Up) {
                    state.focus_tapped_field(&event);
                    if handled && event.is_primary() {
                        state.mirror.handled_pointer(event.pointer_id());
                    }
                }
                if handled {
                    event.prevent_default();
                }
            },
        )?);
    }
    listeners.push(Listener::install_with(
        &target,
        "pointermove",
        Blocking::Passive,
        state,
        |state, event: web_sys::PointerEvent| {
            state.sync_modifiers(mouse_modifiers(&event));
            let samples = coalesced(&event);
            match samples.is_empty() {
                true => state.pointer_move(&event),
                false => samples.iter().for_each(|sample| state.pointer_move(sample)),
            }
        },
    )?);
    listeners.push(Listener::install_with(
        &target,
        "lostpointercapture",
        Blocking::Passive,
        state,
        |state, event: web_sys::PointerEvent| {
            if state.release_press(event.pointer_id()) {
                let contact = contact_of(&event, pointer_kind(&event.pointer_type()));
                state.input(InputEvent::PointerCancel { contact });
            }
        },
    )?);
    listeners.push(Listener::install_with(
        &target,
        "pointerleave",
        Blocking::Passive,
        state,
        |state, _: web_sys::PointerEvent| {
            state.input(InputEvent::PointerLeft);
        },
    )?);
    let layer = state.borrow().mirror.layer();
    for surface in [canvas.as_ref(), layer.as_ref()] {
        listeners.push(Listener::install(
            surface,
            "wheel",
            state,
            |state, event: WheelEvent| {
                if state.wheel(&event) {
                    event.prevent_default();
                }
            },
        )?);
    }
    for (name, direction) in [("keydown", KeyDirection::Down), ("keyup", KeyDirection::Up)] {
        listeners.push(Listener::install(
            &target,
            name,
            state,
            move |state, event: KeyboardEvent| {
                let (key, code) = (event.key(), event.code());
                let held = held_modifiers(&event);
                let browser = BrowserKey {
                    key: &key,
                    code: &code,
                    held,
                    repeat: event.repeat(),
                    composing: event.is_composing(),
                    key_code: event.key_code(),
                };
                state.sync_modifiers(held.modifiers());
                let native_field = state.edits_natively(&event);
                if let Some(key) = state.captured_key(&browser, direction) {
                    if !native_field {
                        event.prevent_default();
                    }
                    let id = state.id;
                    state.flush_pointer();
                    let State { aqua, app, .. } = &mut *state;
                    aqua.dispatch_hardware_key(app, id, key);
                }
                let platform = state.platform;
                match state.keyboard.deliver(direction, &browser, platform) {
                    KeyDelivery::Down { event: key, .. } | KeyDelivery::Up(key)
                        if clipboard::belongs_to_browser(&key) => {}
                    KeyDelivery::Down { event: key, text } => {
                        state.key_down(&event, key, text, held)
                    }
                    KeyDelivery::Up(key) => {
                        if state.input(InputEvent::KeyUp(key)) {
                            event.prevent_default();
                        }
                    }
                    KeyDelivery::Dead
                    | KeyDelivery::Composing
                    | KeyDelivery::Modifier
                    | KeyDelivery::Unpaired => {}
                }
            },
        )?);
    }
    listeners.push(Listener::install(
        &target,
        "mousedown",
        state,
        |_, event: web_sys::MouseEvent| {
            let field = event
                .target()
                .and_then(|target| target.dyn_into::<Element>().ok())
                .and_then(|element| TextControl::of(&element));
            if field.is_some() {
                event.prevent_default();
            }
        },
    )?);
    listeners.push(Listener::install(
        &target,
        "click",
        state,
        |state, event: web_sys::MouseEvent| {
            if !state.mirror.finish_click(&event) {
                state.focus_tapped_field(&event);
            }
        },
    )?);
    listeners.push(Listener::install(
        &target,
        "compositionstart",
        state,
        |state, event: CompositionEvent| {
            if state.edits_natively(&event) {
                let data = event.data();
                state.edit(|session, field| session.compose(field, data.as_deref().unwrap_or("")));
            }
        },
    )?);
    listeners.push(Listener::install(
        &target,
        "compositionupdate",
        state,
        |state, event: CompositionEvent| {
            if state.edits_natively(&event)
                && let Some(marked) = event.data()
            {
                state.session.borrow_mut().preedit(marked);
                state.aqua.drain_ime(&mut state.app, state.id);
            }
        },
    )?);
    listeners.push(Listener::install(
        &target,
        "beforeinput",
        state,
        |state, event: Event| {
            if state.edits_natively(&event) {
                state.read_edit(EditSession::before_edit);
            }
        },
    )?);
    listeners.push(Listener::install(
        &target,
        "input",
        state,
        |state, event: Event| {
            if state.edits_natively(&event) {
                state.edit(EditSession::changed);
            }
        },
    )?);
    listeners.push(Listener::install(
        &target,
        "compositionend",
        state,
        |state, event: CompositionEvent| {
            if state.edits_natively(&event) {
                state.edit(|session, field| session.end_composition(field, event.data()));
            }
        },
    )?);
    let browser = state.borrow().browser.clone();
    let mut viewports: Vec<(EventTarget, &'static str)> =
        vec![(browser.clone().unchecked_into(), "resize")];
    if let Some(visual) = browser.visual_viewport() {
        viewports.push((visual.clone().unchecked_into(), "resize"));
        viewports.push((visual.unchecked_into(), "scroll"));
    }
    for (viewport, event) in viewports {
        listeners.push(Listener::install_with(
            &viewport,
            event,
            Blocking::Passive,
            state,
            move |state, _: Event| {
                if event == "resize" {
                    state.remeasure();
                }
                state.sync_insets();
            },
        )?);
    }
    state.borrow_mut().sync_insets();
    let document: EventTarget = host
        .owner_document()
        .expect("invariant: the mirror host belongs to a document")
        .unchecked_into();
    listeners.push(Listener::install_with(
        &document,
        "selectionchange",
        Blocking::Passive,
        state,
        |state, _: Event| state.selection_changed(),
    )?);
    listeners.push(Listener::install(
        &target,
        "contextmenu",
        state,
        |_, event: web_sys::MouseEvent| {
            if !event.shift_key() {
                event.prevent_default();
            }
        },
    )?);
    for (name, focused) in [("focusin", true), ("focusout", false)] {
        let host_for_focus = host.clone();
        listeners.push(Listener::install(
            &target,
            name,
            state,
            move |state, event: FocusEvent| {
                if state.mirror.is_syncing_focus() {
                    return;
                }
                if focused {
                    state.aqua.drain_access_actions(&mut state.app, state.id);
                }
                let related_inside = event
                    .related_target()
                    .and_then(|target| target.dyn_into::<web_sys::Node>().ok())
                    .is_some_and(|node| host_for_focus.contains(Some(&node)));
                if !related_inside {
                    if !focused {
                        state.release_keys();
                    }
                    state.aqua.dispatch_window_event(
                        &mut state.app,
                        state.id,
                        &WindowEvent::Focused(state.id, focused),
                    );
                }
            },
        )?);
    }
    Ok(listeners)
}

#[derive(Clone, Copy)]
enum PointerPhase {
    Down,
    Up,
    Cancel,
}

const UNMANAGED_GESTURES: [(&str, &str); 5] = [
    ("touch-action", "none"),
    ("user-select", "none"),
    ("-webkit-user-select", "none"),
    ("-webkit-touch-callout", "none"),
    ("-webkit-tap-highlight-color", "transparent"),
];

fn contact_of(event: &web_sys::PointerEvent, kind: PointerKind) -> u64 {
    match kind {
        PointerKind::Mouse => 0,
        PointerKind::Touch | PointerKind::Pen => u64::from(event.pointer_id().unsigned_abs()),
    }
}

fn coalesced(event: &web_sys::PointerEvent) -> Vec<web_sys::PointerEvent> {
    let supported = web_sys::js_sys::Reflect::has(event, &JsValue::from_str("getCoalescedEvents"))
        .expect("invariant: a pointer event is an object");
    match supported {
        true => event
            .get_coalesced_events()
            .iter()
            .filter_map(|sample| sample.dyn_into().ok())
            .collect(),
        false => Vec::new(),
    }
}

fn browser_pointer(event: &web_sys::PointerEvent, kind: PointerKind) -> BrowserPointer {
    BrowserPointer {
        kind,
        pressure: event.pressure(),
        tangential_pressure: event.tangential_pressure(),
        tilt_x: event.tilt_x(),
        tilt_y: event.tilt_y(),
        twist: event.twist(),
        width: event.width(),
        height: event.height(),
    }
}

fn mouse_modifiers(event: &web_sys::MouseEvent) -> Modifiers {
    HeldModifiers {
        shift: event.shift_key(),
        control: event.ctrl_key(),
        alt: event.alt_key(),
        meta: event.meta_key(),
        alt_graph: event.get_modifier_state("AltGraph"),
    }
    .modifiers()
}

fn held_modifiers(event: &KeyboardEvent) -> HeldModifiers {
    HeldModifiers {
        shift: event.shift_key(),
        control: event.ctrl_key(),
        alt: event.alt_key(),
        meta: event.meta_key(),
        alt_graph: event.get_modifier_state("AltGraph"),
    }
}

fn keyboard_platform(browser: &Window) -> KeyboardPlatform {
    match browser.navigator().platform() {
        Ok(platform) => KeyboardPlatform::of(&platform),
        Err(error) => {
            web_sys::console::warn_2(&JsValue::from_str("aqua: navigator.platform"), &error);
            KeyboardPlatform::Other
        }
    }
}
