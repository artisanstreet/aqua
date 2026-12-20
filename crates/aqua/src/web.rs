use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::time::Duration;

use aqua_core::{
    InputEvent, Key, KeyEvent, Modifiers, NamedKey, Point, PointerButton, PointerEvent,
    PointerKind, ScrollDelta,
};
use aqua_graph::Extent;
use aqua_protocol::{AquaWindowId, LogicalSize, ObservedWindowState, WindowEvent};
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use web_sys::{
    AddEventListenerOptions, Event, EventTarget, FocusEvent, FocusOptions, HtmlCanvasElement,
    KeyboardEvent, ResizeObserver, ResizeObserverBoxOptions, ResizeObserverEntry,
    ResizeObserverOptions, WheelEvent, Window,
};

use crate::render::lower::Lowering;
use crate::zoom::NativeChrome;
use crate::{Application, Aqua};

mod access;
mod clipboard;
mod prefs;
mod renderer;
mod viewport;
mod window;

use access::{DomMirror, MirrorHandle};
use renderer::Renderer;
use viewport::{Measurement, Viewport};
use window::Surface;

pub struct BrowserApp<A: Application> {
    state: Rc<RefCell<State<A>>>,
    listeners: Vec<Listener>,
    observer: Option<Observer>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ObservedBox {
    css: LogicalSize,
    device: Option<Extent>,
}

type Animation = Closure<dyn FnMut(f64)>;

struct State<A> {
    browser: Window,
    canvas: HtmlCanvasElement,
    aqua: Aqua,
    app: A,
    id: AquaWindowId,
    viewport: Viewport,
    observed: Option<ObservedBox>,
    max_extent: u32,
    surface: Rc<Surface>,
    callback: Option<Animation>,
    pending: Option<i32>,
    mirror: MirrorHandle,
}

fn measure_canvas(
    browser: &Window,
    canvas: &HtmlCanvasElement,
    observed: Option<ObservedBox>,
    max_extent: u32,
) -> Viewport {
    let observed = observed.unwrap_or_else(|| {
        let rect = canvas.get_bounding_client_rect();
        ObservedBox {
            css: LogicalSize::new(rect.width(), rect.height()),
            device: None,
        }
    });
    let pinch = browser
        .visual_viewport()
        .map_or(1.0, |visual| visual.scale());
    Viewport::fit(Measurement {
        css: observed.css,
        ratio: browser.device_pixel_ratio(),
        pinch,
        device: observed.device,
        max_extent,
    })
}

impl<A: Application> State<A> {
    fn remeasure(&mut self) {
        let next = measure_canvas(&self.browser, &self.canvas, self.observed, self.max_extent);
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

    fn tick(&mut self) {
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
        let max_extent = 16384;
        let viewport = measure_canvas(&browser, &canvas, None, max_extent);
        let id = AquaWindowId::new(1).expect("invariant: the browser window id is nonzero");
        let mut observed = ObservedWindowState::new(id, title.clone(), viewport.logical);
        observed.scale_factor = viewport.scale;
        aqua.replace_clipboard(Box::new(clipboard::BrowserClipboard::default()));
        let surface = Rc::new(Surface::new(viewport));
        aqua.add_native_window(
            observed,
            Rc::new(window::BrowserWindow::new(
                browser.clone(),
                canvas.clone(),
                title,
                surface.clone(),
            )),
            NativeChrome { min_size: None },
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
            observed: None,
            max_extent,
            surface,
            callback: None,
            pending: None,
            mirror: mirror_handle,
        }));
        let listeners = input_listeners(&state)?;
        Ok(Self {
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

const GUARANTEED_EXTENT: u32 = 8192;

pub async fn prepare(canvas: HtmlCanvasElement) -> Result<PreparedCanvas, JsValue> {
    let browser =
        web_sys::window().ok_or_else(|| JsValue::from_str("Aqua requires a browser window"))?;
    canvas.set_tab_index(-1);
    canvas.set_attribute("aria-hidden", "true")?;
    let guaranteed = measure_canvas(&browser, &canvas, None, GUARANTEED_EXTENT);
    let renderer = Renderer::prepare(&canvas, guaranteed).await?;
    let viewport = measure_canvas(&browser, &canvas, None, renderer.max_extent());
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
        aqua.replace_clipboard(Box::new(clipboard::BrowserClipboard::default()));
        let surface = Rc::new(Surface::new(viewport));
        aqua.add_native_window(
            observed,
            Rc::new(window::BrowserWindow::new(
                browser.clone(),
                canvas.clone(),
                title,
                surface.clone(),
            )),
            NativeChrome { min_size: None },
        );
        let (mirror, mirror_handle) = DomMirror::install(&canvas)?;
        aqua.attach_access(id, Box::new(mirror));
        let initial_prefs = prefs::query(&browser);
        aqua.set_preferences(initial_prefs.clone());
        let reduced_motion = aqua.motion_reduced();
        let fonts = aqua.fonts().clone();
        let max_extent = renderer.max_extent();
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
            observed: None,
            max_extent,
            surface,
            callback: None,
            pending: None,
            mirror: mirror_handle,
        }));
        let mut listeners = input_listeners(&state)?;
        listeners.extend(prefs::listeners(&state)?);
        listeners.extend(viewport_listeners(&state)?);
        let observer = Observer::install(&state)?;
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
        Ok(BrowserApp {
            state,
            listeners,
            observer: Some(observer),
        })
    }
}

fn viewport_listeners<A: Application + 'static>(
    state: &Rc<RefCell<State<A>>>,
) -> Result<Vec<Listener>, JsValue> {
    let browser = state.borrow().browser.clone();
    let mut listeners = vec![Listener::install(
        &browser,
        "resize",
        state,
        |state, _event: Event| state.remeasure(),
    )?];
    if let Some(visual) = browser.visual_viewport() {
        listeners.push(Listener::install(
            &visual,
            "resize",
            state,
            |state, _event: Event| state.remeasure(),
        )?);
    }
    Ok(listeners)
}

struct Observer {
    observer: ResizeObserver,
    _callback: Closure<dyn FnMut(js_sys::Array)>,
}

fn observed_box(entry: &ResizeObserverEntry) -> ObservedBox {
    let rect = entry.content_rect();
    let device = js_sys::Reflect::get(entry, &JsValue::from_str("devicePixelContentBoxSize"))
        .ok()
        .filter(|sizes| !sizes.is_undefined())
        .map(|sizes| js_sys::Array::from(&sizes))
        .and_then(|sizes| sizes.get(0).dyn_into::<web_sys::ResizeObserverSize>().ok())
        .map(|size| {
            Extent::new(
                size.inline_size().round() as u32,
                size.block_size().round() as u32,
            )
        });
    ObservedBox {
        css: LogicalSize::new(rect.width(), rect.height()),
        device,
    }
}

fn device_pixel_boxes() -> bool {
    js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("ResizeObserverEntry"))
        .and_then(|entry| js_sys::Reflect::get(&entry, &JsValue::from_str("prototype")))
        .and_then(|prototype| {
            js_sys::Reflect::has(&prototype, &JsValue::from_str("devicePixelContentBoxSize"))
        })
        .is_ok_and(|supported| supported)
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
                    .iter()
                    .rev()
                    .find_map(|entry| entry.dyn_into::<ResizeObserverEntry>().ok())
                    .expect("invariant: a resize observation carries the canvas entry");
                let mut state = state.borrow_mut();
                state.observed = Some(observed_box(&entry));
                state.remeasure();
            });
        let observer = ResizeObserver::new(callback.as_ref().unchecked_ref())?;
        let canvas = state.borrow().canvas.clone();
        let options = ResizeObserverOptions::new();
        options.set_box(match device_pixel_boxes() {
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
        "wheel",
        state,
        |state, event: WheelEvent| {
            let scale = match event.delta_mode() {
                WheelEvent::DOM_DELTA_LINE => 16.0,
                WheelEvent::DOM_DELTA_PAGE => state.viewport.logical.height,
                _ => 1.0,
            };
            let at = point(&state.canvas, event.client_x(), event.client_y());
            let delta = ScrollDelta {
                x: (event.delta_x() * scale) as f32,
                y: (event.delta_y() * scale) as f32,
            };
            if state.input(InputEvent::Scroll { at, delta }) {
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
