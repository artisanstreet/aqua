use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::time::Duration;

use aqua_core::{
    Gesture, InputEvent, Key, KeyEvent, Modifiers, NamedKey, Phase, PointerEvent, PointerKind,
    ScrollPhase,
};
use aqua_protocol::{
    AquaWindowId, ImeBackend, ImeCommand, ImeEvent, LogicalSize, ObservedWindowState, ViewInsets,
    WindowEvent,
};
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use web_sys::{
    AddEventListenerOptions, CompositionEvent, Element, Event, EventTarget, FocusEvent,
    FocusOptions, HtmlCanvasElement, HtmlElement, KeyboardEvent, WheelEvent, Window,
};

use crate::render::lower::Lowering;
use crate::web_access_model::TextLines;
use crate::zoom::NativeChrome;
use crate::{Application, Aqua};

mod access;
pub(crate) mod clipboard;
pub(crate) mod dialogs;
pub(crate) mod drops;
pub(crate) mod notifications;
mod picker;
mod prefs;
mod renderer;
pub(crate) mod transfer;
mod uri_list;
pub(crate) mod console;
pub mod switches;
mod text_scale;
mod canvas_box;
mod ime;
mod insets;
mod keys;
mod pointer;
mod text_control;
mod viewport;
mod window;

pub fn install_diagnostics() {
    console::install_panic_hook();
}

use access::{DomMirror, MirrorHandle};
use canvas_box::{CanvasBox, Placement, PlacementWatch};
use ime::{keyboard_hints, EditSession, FieldState, Refused};
use insets::{css_pixels, view_insets, Edges, Page, Typing};
use keys::{BrowserKey, HeldModifiers, KeyDelivery, KeyDirection, Keyboard, KeyboardPlatform};
use pointer::{
    click_settings, pointer_button, pointer_detail, pointer_kind, wheel_delta, BrowserPointer,
    WheelAction, WheelGestures, WheelUnit,
};
use renderer::Renderer;
use text_control::TextControl;
use viewport::{Density, Viewport};

pub struct BrowserApp<A: Application> {
    state: Rc<RefCell<State<A>>>,
    listeners: Vec<Listener>,
    _root_font: prefs::RootFontWatch,
}

type Animation = Closure<dyn FnMut(f64)>;

struct State<A> {
    browser: Window,
    canvas: HtmlCanvasElement,
    aqua: Aqua,
    app: A,
    id: AquaWindowId,
    viewport: Viewport,
    callback: Option<Animation>,
    pending: Option<i32>,
    mirror: MirrorHandle,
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

impl Viewport {
    fn measure(browser: &Window, canvas: &HtmlCanvasElement, density: Density) -> Self {
        let logical = LogicalSize::new(
            canvas.client_width().max(1) as f64,
            canvas.client_height().max(1) as f64,
        );
        Self::new(logical, browser.device_pixel_ratio(), density)
    }

    fn apply(self, canvas: &HtmlCanvasElement) {
        canvas.set_width(self.physical.width);
        canvas.set_height(self.physical.height);
    }
}

impl<A: Application> State<A> {
    fn tick(&mut self) {
        let next = Viewport::measure(&self.browser, &self.canvas, self.viewport.density);
        if next != self.viewport {
            next.apply(&self.canvas);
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
            prefs::sync_preferences(self);
        }
        self.mirror.clear_click_suppression();
        self.aqua.pump_inbox(&mut self.app);
        self.aqua.drain_access_actions(&mut self.app, self.id);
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
        let now = self.aqua.clock();
        self.aqua.advance_touches(&mut self.app, now);
        self.aqua.draw_ready(&mut self.app, now);
        self.aqua.render_browser_frame();
        self.aqua.pump_inbox(&mut self.app);
        self.bind_editor();
    }

    fn schedule(&mut self) -> Result<(), JsValue> {
        let callback = self
            .callback
            .as_ref()
            .expect("invariant: animation callback is installed");
        self.pending = Some(
            self.browser
                .request_animation_frame(callback.as_ref().unchecked_ref())?,
        );
        Ok(())
    }

    fn input(&mut self, input: InputEvent) -> bool {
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
        self.input(InputEvent::PointerMove(pointer));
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
                self.input(InputEvent::PointerDown(pointer, button))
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
        match outcome.action {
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
        }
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

    fn key_down(&mut self, event: &KeyboardEvent, key: KeyEvent, text: Option<String>) {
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
        if text.is_some() && self.edits_natively(event) {
            return;
        }
        let entered = text.is_some_and(|text| self.input(InputEvent::TextInput { text }));
        if handled || entered {
            event.prevent_default();
            self.show_editor();
            if matches!(key.key, Key::Named(NamedKey::Enter) | Key::Char(' ')) {
                self.mirror.suppress_next_click();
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
        let viewport = Viewport::measure(&browser, &canvas, Density::Logical);
        let id = AquaWindowId::new(1).expect("invariant: the browser window id is nonzero");
        let mut observed = ObservedWindowState::new(id, title.clone(), viewport.logical);
        observed.scale_factor = viewport.scale;
        aqua.replace_clipboard(Box::new(clipboard::BrowserClipboard));
        aqua.add_native_window(
            observed,
            Rc::new(window::BrowserWindow::new(
                browser.clone(),
                canvas.clone(),
                title,
            )),
            NativeChrome {
                min_size: None,
                max_size: None,
            },
        );
        let platform = keyboard_platform(&browser);
        let canvas_box = CanvasBox::new(canvas.clone());
        let placement_watch = PlacementWatch::install(&browser, &canvas, &canvas_box)?;
        let (mirror, mirror_handle) = DomMirror::install(&canvas, Rc::clone(&canvas_box))?;
        aqua.attach_access(id, Box::new(mirror));
        let safe_area = SafeAreaProbe::install(&mirror_handle.host())?;
        let session = Rc::new(RefCell::new(EditSession::default()));
        aqua.attach_ime(
            id,
            Box::new(WebIme {
                session: Rc::clone(&session),
            }),
        );
        aqua.dispatch_start(&mut app, id);
        aqua.dispatch_window_event(&mut app, id, &WindowEvent::Resized(id, viewport.logical));
        let state = Rc::new(RefCell::new(State {
            browser,
            canvas,
            aqua,
            app,
            id,
            viewport,
            callback: None,
            pending: None,
            mirror: mirror_handle,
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
        let root_font = prefs::watch_root_font(&state)?;
        Ok(Self {
            state,
            listeners,
            _root_font: root_font,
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
        let mut state = self.state.borrow_mut();
        if let Some(id) = state.pending.take()
            && let Err(error) = state.browser.cancel_animation_frame(id)
        {
            web_sys::console::error_1(&error);
        }
    }
}

pub struct PreparedCanvas {
    browser: Window,
    canvas: HtmlCanvasElement,
    viewport: Viewport,
    renderer: Renderer,
}

pub async fn prepare(canvas: HtmlCanvasElement) -> Result<PreparedCanvas, JsValue> {
    install_diagnostics();
    let browser =
        web_sys::window().ok_or_else(|| JsValue::from_str("Aqua requires a browser window"))?;
    canvas.set_tab_index(-1);
    canvas.set_attribute("aria-hidden", "true")?;
    let (viewport, renderer) = Renderer::prepare(&browser, &canvas).await?;
    Ok(PreparedCanvas {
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
            browser,
            canvas,
            viewport,
            renderer,
        } = self;
        let id = AquaWindowId::new(1).expect("invariant: the browser window id is nonzero");
        let mut observed = ObservedWindowState::new(id, title.clone(), viewport.logical);
        observed.scale_factor = viewport.scale;
        aqua.replace_clipboard(Box::new(clipboard::BrowserClipboard));
        aqua.add_native_window(
            observed,
            Rc::new(window::BrowserWindow::new(
                browser.clone(),
                canvas.clone(),
                title,
            )),
            NativeChrome {
                min_size: None,
                max_size: None,
            },
        );
        let platform = keyboard_platform(&browser);
        let canvas_box = CanvasBox::new(canvas.clone());
        let placement_watch = PlacementWatch::install(&browser, &canvas, &canvas_box)?;
        let (mirror, mirror_handle) = DomMirror::install(&canvas, Rc::clone(&canvas_box))?;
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
        let reduced_motion = aqua.motion_reduced();
        let fonts = aqua.fonts().clone();
        let runs = aqua.runs().clone();
        let extent = viewport.physical;
        let attached = aqua.attach_render(
            id,
            Box::new(move |context| {
                Box::new(move || {
                    Ok(renderer.frames(
                        extent,
                        Lowering::new(fonts, runs).with_reduced_motion(reduced_motion),
                        context,
                    ))
                })
            }),
            Duration::from_nanos(16_666_667),
        );
        if !attached {
            return Err(JsValue::from_str(
                "Aqua could not attach the browser renderer",
            ));
        }
        aqua.dispatch_start(&mut app, id);
        aqua.dispatch_window_event(&mut app, id, &WindowEvent::Resized(id, viewport.logical));
        aqua.dispatch_window_event(
            &mut app,
            id,
            &WindowEvent::PreferencesChanged(id, initial_prefs),
        );
        let state = Rc::new(RefCell::new(State {
            browser,
            canvas,
            aqua,
            app,
            id,
            viewport,
            callback: None,
            pending: None,
            mirror: mirror_handle,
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
        let weak = Rc::downgrade(&state);
        let mut running = state.borrow_mut();
        running.callback = Some(Closure::new(move |_time: f64| {
            if let Some(state) = weak.upgrade() {
                let mut state = state.borrow_mut();
                state.pending = None;
                state.tick();
                if let Err(error) = state.schedule() {
                    web_sys::console::error_1(&error);
                }
            }
        }));
        running.schedule()?;
        drop(running);
        let root_font = prefs::watch_root_font(&state)?;
        Ok(BrowserApp {
            state,
            listeners,
            _root_font: root_font,
        })
    }
}

fn js_error(error: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&error.to_string())
}

struct Listener {
    target: EventTarget,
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
            }
        });
        let options = AddEventListenerOptions::new();
        options.set_passive(matches!(blocking, Blocking::Passive));
        target.add_event_listener_with_callback_and_add_event_listener_options(
            event,
            handler.as_ref().unchecked_ref(),
            &options,
        )?;
        Ok(Self {
            target: target.clone(),
            event,
            handler,
        })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        if let Err(error) = self
            .target
            .remove_event_listener_with_callback(self.event, self.handler.as_ref().unchecked_ref())
        {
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
                    if handled {
                        state.mirror.suppress_next_click();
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
    listeners.push(Listener::install(
        &target,
        "wheel",
        state,
        |state, event: WheelEvent| {
            if state.wheel(&event) {
                event.prevent_default();
            }
        },
    )?);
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
                let platform = state.platform;
                match state.keyboard.deliver(direction, &browser, platform) {
                    KeyDelivery::Down { event: key, .. } | KeyDelivery::Up(key) if clipboard::belongs_to_browser(&key) => {}
                    KeyDelivery::Down { event: key, text } => state.key_down(&event, key, text),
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
        |state, event: web_sys::MouseEvent| state.focus_tapped_field(&event),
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
            |state, _: Event| state.sync_insets(),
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
