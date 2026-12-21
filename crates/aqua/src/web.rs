use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::time::Duration;

use aqua_core::{
    InputEvent, Key, KeyEvent, Modifiers, NamedKey, Point, PointerButton, PointerDetail,
    PointerEvent, PointerKind, ScrollDelta, ScrollPhase,
};
use aqua_protocol::{AquaWindowId, LogicalSize, ObservedWindowState, WindowEvent};
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use web_sys::{
    AddEventListenerOptions, Event, EventTarget, FocusEvent, FocusOptions, HtmlCanvasElement,
    KeyboardEvent, WheelEvent, Window,
};

use crate::render::lower::Lowering;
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
mod viewport;
mod window;

pub fn install_diagnostics() {
    console::install_panic_hook();
}

use access::{DomMirror, MirrorHandle};
use renderer::Renderer;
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
        self.mirror.flush_deferred();
        if self.mirror.wants_refresh() {
            self.aqua
                .request_window_frame(self.id, aqua_protocol::FrameReason::INPUT);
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
        let (mirror, mirror_handle) = DomMirror::install(&canvas)?;
        aqua.attach_access(id, Box::new(mirror));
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
        let (mirror, mirror_handle) = DomMirror::install(&canvas)?;
        aqua.attach_access(id, Box::new(mirror));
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

impl Listener {
    fn install<A: Application + 'static, E: JsCast + 'static>(
        target: &EventTarget,
        event: &'static str,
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
        options.set_passive(false);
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
    for (name, phase) in [
        ("pointerdown", PointerPhase::Down),
        ("pointerup", PointerPhase::Up),
        ("pointermove", PointerPhase::Move),
        ("pointercancel", PointerPhase::Cancel),
    ] {
        let host_for_pointer = host.clone();
        listeners.push(Listener::install(
            &target,
            name,
            state,
            move |state, event: web_sys::PointerEvent| {
                let (input, is_down) = pointer(&state.canvas, &event, phase);
                if is_down && let Err(error) = state.canvas.set_pointer_capture(event.pointer_id())
                {
                    web_sys::console::error_1(&error);
                }
                let handled = state.input(input);
                if is_down {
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
                } else if matches!(phase, PointerPhase::Up) && handled {
                    state.mirror.suppress_next_click();
                }
                if handled {
                    event.prevent_default();
                }
            },
        )?);
    }
    listeners.push(Listener::install(
        &target,
        "pointerleave",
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
            let at = point(&state.canvas, event.client_x(), event.client_y());
            let (x, y) = (event.delta_x(), event.delta_y());
            let delta = match event.delta_mode() {
                WheelEvent::DOM_DELTA_LINE => ScrollDelta::Lines {
                    x: x as f32,
                    y: y as f32,
                },
                WheelEvent::DOM_DELTA_PAGE => ScrollDelta::Pixels {
                    x: (x * state.viewport.logical.height) as f32,
                    y: (y * state.viewport.logical.height) as f32,
                },
                _ => ScrollDelta::Pixels {
                    x: x as f32,
                    y: y as f32,
                },
            };
            if state.input(InputEvent::Scroll {
                at,
                delta,
                phase: ScrollPhase::NotReported,
                source: aqua_core::ScrollSource::Wheel,
            }) {
                event.prevent_default();
            }
        },
    )?);
    for (name, down) in [("keydown", true), ("keyup", false)] {
        listeners.push(Listener::install(
            &target,
            name,
            state,
            move |state, event: KeyboardEvent| {
                if event.is_composing() {
                    return;
                }
                let (key, text) = keyboard(&event);
                if clipboard::belongs_to_browser(&key) {
                    return;
                }
                if matches!(key.key, Key::Named(NamedKey::Tab))
                    && !key.modifiers.contains(Modifiers::CONTROL)
                    && !key.modifiers.contains(Modifiers::ALT)
                    && !key.modifiers.contains(Modifiers::LOGO)
                    && !state.mirror.has_active_modal()
                {
                    return;
                }
                let handled = state.input(if down {
                    InputEvent::KeyDown(key)
                } else {
                    InputEvent::KeyUp(key)
                });
                let entered =
                    down && text.is_some_and(|text| state.input(InputEvent::TextInput { text }));
                if handled || entered {
                    event.prevent_default();
                    if matches!(key.key, Key::Named(NamedKey::Enter) | Key::Char(' ')) {
                        state.mirror.suppress_next_click();
                    }
                } else if down && state.mirror.dispatch_scroll_key(&key.key, key.modifiers) {
                    event.prevent_default();
                    state.aqua.drain_access_actions(&mut state.app, state.id);
                }
            },
        )?);
    }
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
    Move,
    Cancel,
}

fn point(canvas: &HtmlCanvasElement, x: i32, y: i32) -> Point {
    let rect = canvas.get_bounding_client_rect();
    Point::new(
        (f64::from(x) - rect.left()) as f32,
        (f64::from(y) - rect.top()) as f32,
    )
}

fn pointer(
    canvas: &HtmlCanvasElement,
    event: &web_sys::PointerEvent,
    phase: PointerPhase,
) -> (InputEvent, bool) {
    let kind = match event.pointer_type().as_str() {
        "touch" => PointerKind::Touch,
        "pen" => PointerKind::Pen,
        _ => PointerKind::Mouse,
    };
    let contact = match kind {
        PointerKind::Mouse => 0,
        _ => event.pointer_id() as u64,
    };
    let pointer = PointerEvent {
        contact,
        kind,
        position: point(canvas, event.client_x(), event.client_y()),
        buttons: event.buttons() as u8,
        detail: PointerDetail::NOT_REPORTED,
    };
    let button = match event.button() {
        0 => PointerButton::Primary,
        1 => PointerButton::Middle,
        2 => PointerButton::Secondary,
        other => PointerButton::Extra(other as u8),
    };
    match phase {
        PointerPhase::Down => (InputEvent::PointerDown(pointer, button), true),
        PointerPhase::Up => (InputEvent::PointerUp(pointer, button), false),
        PointerPhase::Move => (InputEvent::PointerMove(pointer), false),
        PointerPhase::Cancel => (InputEvent::PointerCancel { contact }, false),
    }
}

fn keyboard(event: &KeyboardEvent) -> (KeyEvent, Option<String>) {
    let modifiers = [
        (event.shift_key(), Modifiers::SHIFT),
        (event.ctrl_key(), Modifiers::CONTROL),
        (event.alt_key(), Modifiers::ALT),
        (event.meta_key(), Modifiers::LOGO),
    ]
    .into_iter()
    .filter_map(|(active, flag)| active.then_some(flag))
    .fold(Modifiers::NONE, Modifiers::union);
    let label = event.key();
    let named = match label.as_str() {
        "Enter" => NamedKey::Enter,
        "Tab" => NamedKey::Tab,
        "Backspace" => NamedKey::Backspace,
        "Delete" => NamedKey::Delete,
        "Insert" => NamedKey::Insert,
        "Escape" => NamedKey::Escape,
        "ArrowLeft" => NamedKey::Left,
        "ArrowRight" => NamedKey::Right,
        "ArrowUp" => NamedKey::Up,
        "ArrowDown" => NamedKey::Down,
        "Home" => NamedKey::Home,
        "End" => NamedKey::End,
        "PageUp" => NamedKey::PageUp,
        "PageDown" => NamedKey::PageDown,
        "ContextMenu" => NamedKey::ContextMenu,
        other => other
            .strip_prefix('F')
            .and_then(|number| number.parse::<u8>().ok())
            .filter(|number| (1..=24).contains(number))
            .map_or(NamedKey::Unidentified, NamedKey::Function),
    };
    let mut chars = label.chars();
    let printable = chars
        .next()
        .filter(|first| !first.is_control() && chars.next().is_none());
    let key = printable.map_or(Key::Named(named), Key::Char);
    let text = printable
        .filter(|_| !event.meta_key() && !event.ctrl_key() && !event.alt_key())
        .map(|_| label);
    (
        KeyEvent {
            key,
            modifiers,
            repeat: event.repeat(),
        },
        text,
    )
}
