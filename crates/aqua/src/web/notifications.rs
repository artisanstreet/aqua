mod active;

use std::cell::RefCell;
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
use super::Listener;
use active::{Active, Delivery};

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(extends = EventTarget, js_name = Notification)]
    #[derive(Clone)]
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

thread_local! {
    static LIVE: RefCell<Active<[Listener; 3]>> = RefCell::new(Active::new());
}

fn permission(value: &str) -> Result<Permission, NotificationError> {
    match value {
        "granted" => Ok(Permission::Granted),
        "denied" => Ok(Permission::Denied),
        "default" => Ok(Permission::Undecided),
        _ => Err(NotificationError::Native(
            "unrecognized browser notification permission".into(),
        )),
    }
}

fn current_permission() -> Result<Permission, NotificationError> {
    let browser = web_sys::window().ok_or(NotificationError::Unsupported)?;
    match Reflect::get(&browser, &"Notification".into()) {
        Ok(api) if api.is_function() => permission(&Shown::permission()),
        Ok(_) => Err(NotificationError::Unsupported),
        Err(error) => Err(native(&error)),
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
            Ok(answer) => match answer.as_string().as_deref().map(permission) {
                Some(Ok(Permission::Granted)) => granted(),
                Some(Ok(Permission::Denied | Permission::Undecided)) => Err(denied()),
                Some(Err(error)) => Err(error),
                None => Err(NotificationError::Native(
                    "missing browser notification permission".into(),
                )),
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

fn finish(delivery: &Delivery) {
    let delivery = delivery.clone();
    spawn_local(async move {
        LIVE.with_borrow_mut(|live| live.finish(&delivery));
    });
}

fn listen(
    shown: &Shown,
    event: &'static str,
    receive: impl FnMut(Event) + 'static,
) -> Result<Listener, NotificationError> {
    let handler = Closure::wrap(Box::new(receive) as Box<dyn FnMut(Event)>);
    shown
        .add_event_listener_with_callback(event, handler.as_ref().unchecked_ref())
        .map_err(|error| native(&error))?;
    Ok(Listener {
        target: shown.clone().into(),
        event,
        handler,
    })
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
    LIVE.with_borrow_mut(|live| {
        live.replace(&notification.tag, |delivery| {
            let clicked = listen(&shown, "click", {
                let shown = shown.clone();
                let tag = notification.tag.clone();
                let delivery = delivery.clone();
                move |event| {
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
                    finish(&delivery);
                }
            })?;
            let closed = listen(&shown, "close", {
                let delivery = delivery.clone();
                move |_| finish(&delivery)
            })?;
            let failed = listen(&shown, "error", move |_| {
                finish(&delivery);
                failures(NotificationError::Native(
                    "the browser could not show the notification".into(),
                ));
            })?;
            Ok([clicked, closed, failed])
        })
    })
}
