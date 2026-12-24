use std::cell::{Cell, OnceCell, RefCell};
use std::collections::BTreeMap;
use std::rc::{Rc, Weak};

use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use web_sys::{MessageChannel, MessageEvent, MessagePort, Window};

use super::pacing::Plan;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Armed {
    Disconnected,
    Idle,
    Frame(i32),
    Task(u64),
    Timer(i32),
}

pub(super) struct Pacer {
    browser: Window,
    armed: Cell<Armed>,
    tokens: Cell<u64>,
    port: MessagePort,
    receiver: MessagePort,
    frame: OnceCell<Closure<dyn FnMut(f64)>>,
    timer: OnceCell<Closure<dyn FnMut()>>,
    task: OnceCell<Closure<dyn FnMut(MessageEvent)>>,
    waker: u64,
}

thread_local! {
    static PACERS: RefCell<BTreeMap<u64, Weak<Pacer>>> = const { RefCell::new(BTreeMap::new()) };
    static NEXT: Cell<u64> = const { Cell::new(0) };
}

fn poke(waker: u64) {
    let pacer = PACERS.with(|pacers| pacers.borrow().get(&waker).and_then(Weak::upgrade));
    if let Some(pacer) = pacer {
        pacer.poke();
    }
}

impl Pacer {
    pub(super) fn new(browser: Window) -> Result<Rc<Self>, JsValue> {
        let channel = MessageChannel::new()?;
        let waker = NEXT.with(|next| {
            let id = next.get();
            next.set(id + 1);
            id
        });
        let pacer = Rc::new(Self {
            browser,
            armed: Cell::new(Armed::Disconnected),
            tokens: Cell::new(0),
            port: channel.port2(),
            receiver: channel.port1(),
            frame: OnceCell::new(),
            timer: OnceCell::new(),
            task: OnceCell::new(),
            waker,
        });
        PACERS.with(|pacers| pacers.borrow_mut().insert(waker, Rc::downgrade(&pacer)));
        Ok(pacer)
    }

    pub(super) fn install(
        &self,
        frame: Closure<dyn FnMut(f64)>,
        timer: Closure<dyn FnMut()>,
        task: Closure<dyn FnMut(MessageEvent)>,
    ) {
        self.armed.set(Armed::Idle);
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

    pub(super) fn waker(&self) -> crate::inbox::Waker {
        let waker = self.waker;
        std::sync::Arc::new(move || poke(waker))
    }

    pub(super) fn fired(&self) {
        self.armed.set(Armed::Idle);
    }

    pub(super) fn accepts(&self, token: u64) -> bool {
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

    pub(super) fn arm(&self, plan: Plan) -> Result<(), JsValue> {
        match (self.armed.get(), plan) {
            (Armed::Disconnected, _)
            | (Armed::Frame(_), Plan::Frame)
            | (Armed::Task(_), Plan::Task) => Ok(()),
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
                let millis = i32::try_from(wait.as_nanos().div_ceil(1_000_000)).unwrap_or(i32::MAX);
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
            Armed::Task(_) | Armed::Idle | Armed::Disconnected => Ok(()),
        }
    }
}

impl Drop for Pacer {
    fn drop(&mut self) {
        PACERS.with(|pacers| pacers.borrow_mut().remove(&self.waker));
        self.receiver.set_onmessage(None);
        self.receiver.close();
        self.port.close();
        if let Err(error) = self.cancel(self.armed.get()) {
            web_sys::console::error_1(&error);
        }
    }
}
