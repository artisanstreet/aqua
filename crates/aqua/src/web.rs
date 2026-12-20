use std::cell::{Cell, OnceCell, RefCell};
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
    KeyboardEvent, MessageChannel, MessageEvent, MessagePort, ResizeObserver,
    ResizeObserverBoxOptions, ResizeObserverEntry, ResizeObserverOptions, WheelEvent, Window,
};
use web_time::Instant as WallInstant;

use crate::zoom::NativeChrome;
use crate::{Application, Aqua};

mod access;
mod clipboard;
mod pacing;
mod prefs;
mod renderer;
mod viewport;
mod window;

use access::{DomMirror, MirrorHandle};
use pacing::{Demand, Gpu, Plan, Refresh, Visibility};
use renderer::{Completion, Renderer, Wiring};
use viewport::{Measurement, Viewport};
use window::Surface;

pub struct BrowserApp<A: Application> {
    state: Rc<RefCell<State<A>>>,
    listeners: Vec<Listener>,
    observer: Option<Observer>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Armed {
    Idle,
    Frame(i32),
    Task(u64),
    Timer(i32),
}

struct Pacer {
    browser: Window,
    armed: Cell<Armed>,
    tokens: Cell<u64>,
    port: MessagePort,
    receiver: MessagePort,
    frame: OnceCell<Closure<dyn FnMut(f64)>>,
    timer: OnceCell<Closure<dyn FnMut()>>,
    task: OnceCell<Closure<dyn FnMut(MessageEvent)>>,
    waker: usize,
}

thread_local! {
    static PACERS: RefCell<Vec<Weak<Pacer>>> = const { RefCell::new(Vec::new()) };
}

fn poke(waker: usize) {
    let pacer = PACERS.with(|pacers| pacers.borrow().get(waker).and_then(Weak::upgrade));
    if let Some(pacer) = pacer {
        pacer.poke();
    }
}

impl Pacer {
    fn new(browser: Window) -> Result<Rc<Self>, JsValue> {
        let channel = MessageChannel::new()?;
        let pacer = Rc::new_cyclic(|this: &Weak<Pacer>| {
            let waker = PACERS.with(|pacers| {
                let mut pacers = pacers.borrow_mut();
                let free = pacers.iter().position(|slot| slot.strong_count() == 0);
                match free {
                    Some(index) => {
                        pacers[index] = this.clone();
                        index
                    }
                    None => {
                        pacers.push(this.clone());
                        pacers.len() - 1
                    }
                }
            });
            Self {
                browser,
                armed: Cell::new(Armed::Idle),
                tokens: Cell::new(0),
                port: channel.port2(),
                receiver: channel.port1(),
                frame: OnceCell::new(),
                timer: OnceCell::new(),
                task: OnceCell::new(),
                waker,
            }
        });
        Ok(pacer)
    }

    fn install(
        &self,
        frame: Closure<dyn FnMut(f64)>,
        timer: Closure<dyn FnMut()>,
        task: Closure<dyn FnMut(MessageEvent)>,
    ) {
        self.receiver
            .set_onmessage(Some(task.as_ref().unchecked_ref()));
        assert!(
            self.frame.set(frame).is_ok()
                && self.timer.set(timer).is_ok()
                && self.task.set(task).is_ok(),
            "invariant: pacer {} callbacks are installed once",
            self.waker
        );
    }

    fn waker(&self) -> crate::inbox::Waker {
        let waker = self.waker;
        std::sync::Arc::new(move || poke(waker))
    }

    fn fired(&self) {
        self.armed.set(Armed::Idle);
    }

    fn accepts(&self, token: u64) -> bool {
        match self.armed.get() == Armed::Task(token) {
            true => {
                self.armed.set(Armed::Idle);
                true
            }
            false => false,
        }
    }

    fn poke(&self) {
        if matches!(self.armed.get(), Armed::Idle | Armed::Timer(_))
            && let Err(error) = self.arm(Plan::Task)
        {
            web_sys::console::error_1(&error);
        }
    }

    fn arm(&self, plan: Plan) -> Result<(), JsValue> {
        match (self.armed.get(), plan) {
            (Armed::Frame(_), Plan::Frame) | (Armed::Task(_), Plan::Task) => Ok(()),
            (current, plan) => {
                self.cancel(current)?;
                self.armed.set(Armed::Idle);
                let next = self.start(plan)?;
                self.armed.set(next);
                Ok(())
            }
        }
    }

    fn start(&self, plan: Plan) -> Result<Armed, JsValue> {
        match plan {
            Plan::Frame => {
                let frame = self
                    .frame
                    .get()
                    .expect("invariant: the frame callback is installed before arming");
                Ok(Armed::Frame(
                    self.browser
                        .request_animation_frame(frame.as_ref().unchecked_ref())?,
                ))
            }
            Plan::Task => {
                let token = self.tokens.get().wrapping_add(1);
                self.tokens.set(token);
                self.port.post_message(&JsValue::from_f64(token as f64))?;
                Ok(Armed::Task(token))
            }
            Plan::Timer(wait) => {
                let timer = self
                    .timer
                    .get()
                    .expect("invariant: the timer callback is installed before arming");
                let millis = i32::try_from(wait.as_millis()).unwrap_or(i32::MAX);
                Ok(Armed::Timer(
                    self.browser
                        .set_timeout_with_callback_and_timeout_and_arguments_0(
                            timer.as_ref().unchecked_ref(),
                            millis,
                        )?,
                ))
            }
            Plan::AwaitGpu | Plan::Idle => Ok(Armed::Idle),
        }
    }

    fn cancel(&self, armed: Armed) -> Result<(), JsValue> {
        match armed {
            Armed::Frame(handle) => self.browser.cancel_animation_frame(handle),
            Armed::Timer(handle) => {
                self.browser.clear_timeout_with_handle(handle);
                Ok(())
            }
            Armed::Task(_) | Armed::Idle => Ok(()),
        }
    }
}

impl Drop for Pacer {
    fn drop(&mut self) {
        self.receiver.set_onmessage(None);
        if let Err(error) = self.cancel(self.armed.get()) {
            web_sys::console::error_1(&error);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ObservedBox {
    css: LogicalSize,
    device: Option<Extent>,
}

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
    mirror: MirrorHandle,
    pacer: Rc<Pacer>,
    completion: Completion,
    visibility: Visibility,
    refresh: Refresh,
    last_frame: Option<f64>,
    render_at: Option<WallInstant>,
    pointer: Option<PointerEvent>,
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

fn document_hidden(browser: &Window) -> Visibility {
    match browser.document().is_some_and(|document| document.hidden()) {
        true => Visibility::Hidden,
        false => Visibility::Shown,
    }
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

    fn set_visibility(&mut self, visibility: Visibility) {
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
    }

    fn service(&mut self) {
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
    }

    fn draw(&mut self) {
        self.flush_pointer();
        let now = self.aqua.clock();
        self.aqua.advance_touches(&mut self.app, now);
        self.aqua.draw_ready(&mut self.app, now);
        self.render_at = self.aqua.render_browser_frame();
        self.aqua.pump_inbox(&mut self.app);
    }

    #[cfg(feature = "testing")]
    fn tick(&mut self) {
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
        if !self.completion.pending() {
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
        Demand {
            frame_in: [app, render, pointer].into_iter().flatten().min(),
            inbox: !self.aqua.inbox().is_empty(),
            visibility: self.visibility,
            gpu: match self.completion.pending() {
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
        let surface = Rc::new(Surface::new(viewport, None));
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
        let pacer = Pacer::new(browser.clone())?;
        let state = Rc::new(RefCell::new(State {
            visibility: document_hidden(&browser),
            browser,
            canvas,
            aqua,
            app,
            id,
            viewport,
            observed: None,
            max_extent,
            surface,
            mirror: mirror_handle,
            pacer,
            completion: Completion::Immediate,
            refresh: Refresh::default(),
            last_frame: None,
            render_at: None,
            pointer: None,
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
        let state = self.state.borrow();
        state.aqua.inbox().set_waker(None);
        if let Err(error) = state.pacer.arm(Plan::Idle) {
            web_sys::console::error_1(&error);
        }
    }
}

pub struct PreparedCanvas {
    browser: Window,
    canvas: HtmlCanvasElement,
    viewport: Viewport,
    renderer: Renderer,
    refresh: Refresh,
}

async fn next_frame(browser: &Window) -> Result<Option<f64>, JsValue> {
    let mut armed: Result<(), JsValue> = Ok(());
    let promise = js_sys::Promise::new(&mut |resolve, _reject| {
        armed = browser
            .request_animation_frame(&resolve)
            .and_then(|_| {
                browser.set_timeout_with_callback_and_timeout_and_arguments_0(
                    &resolve,
                    REFRESH_PROBE_TIMEOUT_MS,
                )
            })
            .map(|_| ());
    });
    armed?;
    let fired = wasm_bindgen_futures::JsFuture::from(promise).await?;
    Ok(fired.as_f64())
}

const GUARANTEED_EXTENT: u32 = 8192;
const REFRESH_PROBE_FRAMES: usize = 6;
const REFRESH_PROBE_TIMEOUT_MS: i32 = 100;

async fn probe_refresh(browser: &Window) -> Result<Refresh, JsValue> {
    let mut refresh = Refresh::default();
    let mut previous = None;
    for _ in 0..REFRESH_PROBE_FRAMES {
        let Some(time) = next_frame(browser).await? else {
            break;
        };
        if let Some(previous) = previous.replace(time) {
            refresh.observe(Duration::from_secs_f64(
                ((time - previous) / 1000.0).max(0.0),
            ));
        }
    }
    Ok(refresh)
}

pub async fn prepare(canvas: HtmlCanvasElement) -> Result<PreparedCanvas, JsValue> {
    let browser =
        web_sys::window().ok_or_else(|| JsValue::from_str("Aqua requires a browser window"))?;
    canvas.set_tab_index(-1);
    canvas.set_attribute("aria-hidden", "true")?;
    let refresh = probe_refresh(&browser).await?;
    let guaranteed = measure_canvas(&browser, &canvas, None, GUARANTEED_EXTENT);
    let renderer = Renderer::prepare(&canvas, guaranteed).await?;
    let viewport = measure_canvas(&browser, &canvas, None, renderer.max_extent());
    Ok(PreparedCanvas {
        browser,
        canvas,
        viewport,
        renderer,
        refresh,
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
            refresh,
        } = self;
        let id = AquaWindowId::new(1).expect("invariant: the browser window id is nonzero");
        let mut observed = ObservedWindowState::new(id, title.clone(), viewport.logical);
        observed.scale_factor = viewport.scale;
        aqua.replace_clipboard(Box::new(clipboard::BrowserClipboard::default()));
        let surface = Rc::new(Surface::new(viewport, refresh.interval()));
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
        let wiring = Wiring {
            fonts: aqua.fonts().clone(),
            runs: aqua.runs().clone(),
            clear: aqua
                .config()
                .backdrop_color
                .unwrap_or(aqua_core::Oklch::BLACK),
            reduced_motion: aqua.motion_reduced(),
        };
        let max_extent = renderer.max_extent();
        let completion = renderer.completion();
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
        aqua.dispatch_start(&mut app, id);
        aqua.dispatch_window_event(&mut app, id, &WindowEvent::Resized(id, viewport.logical));
        aqua.dispatch_window_event(
            &mut app,
            id,
            &WindowEvent::PreferencesChanged(id, initial_prefs),
        );
        let pacer = Pacer::new(browser.clone())?;
        let visibility = document_hidden(&browser);
        if visibility == Visibility::Hidden {
            aqua.dispatch_window_event(&mut app, id, &WindowEvent::Occluded(id, true));
        }
        aqua.inbox().set_waker(Some(pacer.waker()));
        completion.wake_with(pacer.waker());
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
            mirror: mirror_handle,
            pacer: pacer.clone(),
            completion,
            visibility,
            refresh,
            last_frame: None,
            render_at: None,
            pointer: None,
        }));
        let mut listeners = input_listeners(&state)?;
        listeners.extend(prefs::listeners(&state)?);
        listeners.extend(frame_listeners(&state)?);
        let observer = Observer::install(&state)?;
        install_pacing(&state, &pacer);
        state.borrow_mut().reschedule();
        Ok(BrowserApp {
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

fn frame_listeners<A: Application + 'static>(
    state: &Rc<RefCell<State<A>>>,
) -> Result<Vec<Listener>, JsValue> {
    let browser = state.borrow().browser.clone();
    let mut listeners = Vec::new();
    if let Some(document) = browser.document() {
        listeners.push(Listener::install(
            &document.unchecked_into::<EventTarget>(),
            "visibilitychange",
            state,
            |state, _event: Event| {
                let visibility = document_hidden(&state.browser);
                state.set_visibility(visibility);
            },
        )?);
    }
    listeners.push(Listener::install(
        &browser,
        "resize",
        state,
        |state, _event: Event| state.remeasure(),
    )?);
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
                state.reschedule();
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
                state.reschedule();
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
                if let InputEvent::PointerMove(moved) = input {
                    state.coalesce_pointer(moved);
                    return;
                }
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
