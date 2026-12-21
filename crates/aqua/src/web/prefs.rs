use std::cell::RefCell;
use std::rc::Rc;

use aqua_core::{Reading, Srgba8};
use aqua_protocol::prefs::{
    ForcedColors, PrefState, PreferenceSource, SystemColors, SystemPrefs, TextScale,
};
use aqua_protocol::{ColorScheme, WindowEvent};
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use web_sys::{Element, HtmlElement, EventTarget, MediaQueryListEvent, Window};

use super::{text_scale, Listener, State};
use crate::Application;

#[wasm_bindgen]
extern "C" {
    type ResizeObserver;

    #[wasm_bindgen(constructor, catch)]
    fn new(callback: &Closure<dyn FnMut()>) -> Result<ResizeObserver, JsValue>;

    #[wasm_bindgen(method)]
    fn observe(this: &ResizeObserver, target: &Element);

    #[wasm_bindgen(method)]
    fn disconnect(this: &ResizeObserver);
}

const ROOT_FONT_PROBE: &str = "position:fixed;left:0;top:0;width:1rem;height:1rem;visibility:hidden;pointer-events:none;contain:strict";

const REDUCED_MOTION_QUERY: &str = "(prefers-reduced-motion: reduce)";
const HIGH_CONTRAST_QUERY: &str = "(prefers-contrast: more)";
const FORCED_COLORS_QUERY: &str = "(forced-colors: active)";
const DARK_SCHEME_QUERY: &str = "(prefers-color-scheme: dark)";
const LIGHT_SCHEME_QUERY: &str = "(prefers-color-scheme: light)";
const REDUCED_TRANSPARENCY_QUERY: &str = "(prefers-reduced-transparency: reduce)";

const WATCHED_QUERIES: &[&str] = &[
    REDUCED_MOTION_QUERY,
    HIGH_CONTRAST_QUERY,
    FORCED_COLORS_QUERY,
    DARK_SCHEME_QUERY,
    LIGHT_SCHEME_QUERY,
    REDUCED_TRANSPARENCY_QUERY,
];

fn match_pref(browser: &Window, query: &str) -> PrefState {
    match browser.match_media(query) {
        Ok(Some(list)) => {
            if list.matches() {
                PrefState::On
            } else {
                PrefState::Off
            }
        }
        _ => PrefState::Unknown,
    }
}

fn match_color_scheme(browser: &Window) -> ColorScheme {
    match (
        match_pref(browser, DARK_SCHEME_QUERY),
        match_pref(browser, LIGHT_SCHEME_QUERY),
    ) {
        (PrefState::On, _) => ColorScheme::Dark,
        (_, PrefState::On) => ColorScheme::Light,
        _ => ColorScheme::Unknown,
    }
}

fn query_text_scale(browser: &Window) -> TextScale {
    let Some(document) = browser.document() else {
        return TextScale::NORMAL;
    };
    let Some(root) = document.document_element() else {
        return TextScale::NORMAL;
    };
    let Ok(Some(style)) = browser.get_computed_style(&root) else {
        return TextScale::NORMAL;
    };
    let Ok(value) = style.get_property_value("font-size") else {
        return TextScale::NORMAL;
    };
    text_scale::from_root_font(&value)
}

fn channel(text: &str) -> Option<u8> {
    let value = text.trim().parse::<f64>().ok()?;
    value
        .is_finite()
        .then(|| value.round().clamp(0.0, 255.0) as u8)
}

fn opacity(text: Option<&str>) -> Option<u8> {
    match text {
        None => Some(255),
        Some(text) => {
            let value = text.trim().parse::<f64>().ok()?;
            value
                .is_finite()
                .then(|| (value.clamp(0.0, 1.0) * 255.0).round() as u8)
        }
    }
}

pub(crate) fn computed_color(css_value: &str) -> Option<Srgba8> {
    let trimmed = css_value.trim();
    let inner = trimmed
        .strip_prefix("rgba(")
        .or_else(|| trimmed.strip_prefix("rgb("))?
        .strip_suffix(')')?;
    let mut parts = inner.split(',');
    let red = channel(parts.next()?)?;
    let green = channel(parts.next()?)?;
    let blue = channel(parts.next()?)?;
    let alpha = opacity(parts.next())?;
    parts
        .next()
        .is_none()
        .then_some(Srgba8::new(red, green, blue, alpha))
}

struct Probe {
    browser: Window,
    element: HtmlElement,
}

impl Probe {
    fn attach(browser: &Window) -> Option<Self> {
        let document = browser.document()?;
        let element: HtmlElement = document.create_element("span").ok()?.dyn_into().ok()?;
        element.style().set_property("display", "none").ok()?;
        document.document_element()?.append_child(&element).ok()?;
        Some(Self {
            browser: browser.clone(),
            element,
        })
    }

    fn resolve(&self, keyword: &str) -> Reading<Srgba8> {
        let style = self.element.style();
        let assigned = style.set_property("color", keyword).is_ok()
            && style
                .get_property_value("color")
                .is_ok_and(|value| !value.is_empty());
        let computed = assigned
            .then(|| {
                self.browser
                    .get_computed_style(&self.element)
                    .ok()
                    .flatten()
            })
            .flatten()
            .and_then(|computed| computed.get_property_value("color").ok());
        computed.as_deref().and_then(computed_color).into()
    }

    fn palette(&self) -> Reading<SystemColors> {
        let colors = [
            "Canvas",
            "CanvasText",
            "LinkText",
            "GrayText",
            "Highlight",
            "HighlightText",
            "ButtonFace",
            "ButtonText",
        ]
        .map(|keyword| self.resolve(keyword).reported());
        match colors {
            [Some(canvas), Some(canvas_text), Some(link_text), Some(gray_text), Some(highlight), Some(highlight_text), Some(button_face), Some(button_text)] => {
                Reading::Reported(SystemColors {
                    canvas,
                    canvas_text,
                    link_text,
                    gray_text,
                    highlight,
                    highlight_text,
                    button_face,
                    button_text,
                })
            }
            _ => Reading::NotReported,
        }
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.element.remove();
    }
}

fn forced_colors(browser: &Window, probe: Option<&Probe>) -> ForcedColors {
    match match_pref(browser, FORCED_COLORS_QUERY) {
        PrefState::On => ForcedColors::On {
            theme: Reading::NotReported,
            palette: probe.map_or(Reading::NotReported, Probe::palette),
        },
        PrefState::Off => ForcedColors::Off,
        PrefState::Unknown => ForcedColors::Unknown,
    }
}

pub(super) fn query(browser: &Window) -> SystemPrefs {
    let probe = Probe::attach(browser);
    SystemPrefs {
        reduce_motion: match_pref(browser, REDUCED_MOTION_QUERY),
        reduce_transparency: match_pref(browser, REDUCED_TRANSPARENCY_QUERY),
        high_contrast: match_pref(browser, HIGH_CONTRAST_QUERY),
        forced_colors: forced_colors(browser, probe.as_ref()),
        accent: probe
            .as_ref()
            .map_or(Reading::NotReported, |probe| probe.resolve("AccentColor")),
        text_scale: query_text_scale(browser),
        theme: match_color_scheme(browser),
        source: PreferenceSource::Browser,
    }
}

pub(super) fn listeners<A: Application + 'static>(
    state: &Rc<RefCell<State<A>>>,
) -> Result<Vec<Listener>, JsValue> {
    let browser = state.borrow().browser.clone();
    let mut installed = Vec::new();
    for query_str in WATCHED_QUERIES {
        let Ok(Some(list)) = browser.match_media(query_str) else {
            continue;
        };
        let target: EventTarget = list.unchecked_into();
        installed.push(Listener::install(
            &target,
            "change",
            state,
            |state, _event: MediaQueryListEvent| {
                sync_preferences(state);
            },
        )?);
    }
    Ok(installed)
}

pub(super) struct RootFontWatch {
    probe: Element,
    observer: ResizeObserver,
    _resized: Closure<dyn FnMut()>,
}

impl Drop for RootFontWatch {
    fn drop(&mut self) {
        self.observer.disconnect();
        self.probe.remove();
    }
}

pub(super) fn watch_root_font<A: Application + 'static>(
    state: &Rc<RefCell<State<A>>>,
) -> Result<RootFontWatch, JsValue> {
    let document = state
        .borrow()
        .browser
        .document()
        .ok_or_else(|| JsValue::from_str("the browser window has no document"))?;
    let root = document
        .document_element()
        .ok_or_else(|| JsValue::from_str("the document has no root element"))?;
    let probe = document.create_element("div")?;
    probe.set_attribute("aria-hidden", "true")?;
    probe.set_attribute("style", ROOT_FONT_PROBE)?;
    root.append_child(&probe)?;
    let weak = Rc::downgrade(state);
    let resized: Closure<dyn FnMut()> = Closure::new(move || {
        if let Some(state) = weak.upgrade() {
            sync_preferences(&mut state.borrow_mut());
        }
    });
    let observer = ResizeObserver::new(&resized)?;
    observer.observe(&probe);
    Ok(RootFontWatch {
        probe,
        observer,
        _resized: resized,
    })
}

pub(super) fn sync_preferences<A: Application>(state: &mut State<A>) {
    let next = query(&state.browser);
    if next != *state.aqua.preferences() {
        let scheme = next.theme;
        let theme_changed = scheme != state.aqua.preferences().theme;
        state.aqua.dispatch_window_event(
            &mut state.app,
            state.id,
            &WindowEvent::PreferencesChanged(state.id, next),
        );
        if theme_changed {
            state.aqua.dispatch_window_event(
                &mut state.app,
                state.id,
                &WindowEvent::ThemeChanged(state.id, scheme),
            );
        }
    }
}
