use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use aqua_shell::notifications::{
    Notification, NotificationError, NotificationResponse, ResponseHandler,
};
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::js_sys::{Object, Promise, Reflect};
use web_sys::{Event, EventTarget};

use super::transfer::describe;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(extends = EventTarget, js_name = Notification)]
    type Shown;

    #[wasm_bindgen(constructor, catch, js_class = "Notification")]
    fn new(title: &str, options: &Object) -> Result<Shown, JsValue>;

    #[wasm_bindgen(static_method_of = Shown, getter, js_class = "Notification")]
    fn permission() -> String;

    #[wasm_bindgen(static_method_of = Shown, catch, js_class = "Notification", js_name = requestPermission)]
    fn request_permission() -> Result<Promise, JsValue>;

    #[wasm_bindgen(method)]
    fn close(this: &Shown);
}

pub(crate) type Failures = Rc<dyn Fn(NotificationError)>;

enum Permission {
    Granted,
    Denied,
    Undecided,
}

struct Live {
    generation: u64,
    _shown: Shown,
    _listeners: Vec<Closure<dyn FnMut(Event)>>,
}

thread_local! {
    static LIVE: RefCell<HashMap<String, Live>> = RefCell::default();
    static GENERATION: Cell<u64> = const { Cell::new(0) };
}

fn permission(value: &str) -> Permission {
    match value {
        "granted" => Permission::Granted,
        "denied" => Permission::Denied,
        _ => Permission::Undecided,
    }
}

fn current_permission() -> Result<Permission, NotificationError> {
    let browser = web_sys::window().ok_or(NotificationError::Unsupported)?;
    match Reflect::has(&browser, &"Notification".into()) {
        Ok(true) => Ok(permission(&Shown::permission())),
        Ok(false) | Err(_) => Err(NotificationError::Unsupported),
    }
}

fn denied() -> NotificationError {
    NotificationError::Native("the browser denied notifications for this page".into())
}

fn native(error: &JsValue) -> NotificationError {
    NotificationError::Native(describe(error))
}

fn ask(
    failures: Failures,
    granted: impl FnOnce() -> Result<(), NotificationError> + 'static,
) -> Result<(), NotificationError> {
    let asked = Shown::request_permission().map_err(|error| native(&error))?;
    spawn_local(async move {
        let answered = match JsFuture::from(asked).await {
            Ok(answer) => match permission(&answer.as_string().unwrap_or_default()) {
                Permission::Granted => granted(),
                Permission::Denied | Permission::Undecided => Err(denied()),
            },
            Err(error) => Err(native(&error)),
        };
        if let Err(error) = answered {
            failures(error);
        }
    });
    Ok(())
}

pub(crate) fn enable(failures: Failures) -> Result<(), NotificationError> {
    match current_permission()? {
        Permission::Granted => Ok(()),
        Permission::Denied => Err(denied()),
        Permission::Undecided => ask(failures, || Ok(())),
    }
}

pub(crate) fn send(
    notification: Notification,
    respond: ResponseHandler,
    failures: Failures,
) -> Result<(), NotificationError> {
    notification.validate()?;
    if !notification.actions.is_empty() {
        return Err(NotificationError::Unsupported);
    }
    match current_permission()? {
        Permission::Granted => show(&notification, respond, failures),
        Permission::Denied => Err(denied()),
        Permission::Undecided => {
            let reporting = Rc::clone(&failures);
            ask(failures, move || show(&notification, respond, reporting))
        }
    }
}

fn forget(tag: &str, generation: u64) {
    LIVE.with_borrow_mut(|live| {
        if live
            .get(tag)
            .is_some_and(|entry| entry.generation == generation)
        {
            live.remove(tag);
        }
    });
}

fn show(
    notification: &Notification,
    respond: ResponseHandler,
    failures: Failures,
) -> Result<(), NotificationError> {
    let options = Object::new();
    for (key, value) in [
        ("body", JsValue::from_str(&notification.body)),
        ("tag", JsValue::from_str(&notification.tag)),
        ("renotify", JsValue::TRUE),
    ] {
        Reflect::set(&options, &key.into(), &value).map_err(|error| native(&error))?;
    }
    let shown = Shown::new(&notification.title, &options).map_err(|error| native(&error))?;
    let generation = GENERATION.get() + 1;
    GENERATION.set(generation);

    let tag = notification.tag.clone();
    let clicked: Closure<dyn FnMut(Event)> = Closure::new({
        let shown = shown.clone().unchecked_into::<Shown>();
        let tag = tag.clone();
        move |event: Event| {
            event.prevent_default();
            if let Some(browser) = web_sys::window()
                && let Err(error) = browser.focus()
            {
                web_sys::console::warn_1(&error);
            }
            respond(NotificationResponse {
                tag: tag.clone(),
                action_id: None,
            });
            shown.close();
        }
    });
    let closed: Closure<dyn FnMut(Event)> = Closure::new({
        let tag = tag.clone();
        move |_| {
            let tag = tag.clone();
            spawn_local(async move { forget(&tag, generation) });
        }
    });
    let failed: Closure<dyn FnMut(Event)> = Closure::new(move |_| {
        failures(NotificationError::Native(
            "the browser could not show the notification".into(),
        ));
    });
    for (name, listener) in [("click", &clicked), ("close", &closed), ("error", &failed)] {
        shown
            .add_event_listener_with_callback(name, listener.as_ref().unchecked_ref())
            .map_err(|error| native(&error))?;
    }
    LIVE.with_borrow_mut(|live| {
        live.insert(
            tag,
            Live {
                generation,
                _shown: shown,
                _listeners: vec![clicked, closed, failed],
            },
        )
    });
    Ok(())
}
