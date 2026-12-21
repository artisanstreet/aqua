use std::cell::RefCell;
use std::rc::Rc;

use aqua_protocol::prefs::{PrefState, PreferenceSource, SystemPrefs, TextScale};
use aqua_protocol::{ColorScheme, WindowEvent};
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{EventTarget, MediaQueryListEvent, Window};

use super::{Listener, State};
use crate::Application;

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

pub(crate) fn text_scale_from_root_font_px(css_value: &str) -> TextScale {
    let trimmed = css_value.trim();
    let Some(number) = trimmed.strip_suffix("px") else {
        return TextScale::NORMAL;
    };
    let Ok(px) = number.trim().parse::<f64>() else {
        return TextScale::NORMAL;
    };
    if !px.is_finite() || px <= 0.0 {
        return TextScale::NORMAL;
    }
    let percent = ((px / 16.0) * 100.0).round().clamp(100.0, 225.0) as u32;
    TextScale::from_percent(percent)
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
    text_scale_from_root_font_px(&value)
}

pub(super) fn query(browser: &Window) -> SystemPrefs {
    SystemPrefs {
        reduce_motion: match_pref(browser, REDUCED_MOTION_QUERY),
        reduce_transparency: match_pref(browser, REDUCED_TRANSPARENCY_QUERY),
        high_contrast: match_pref(browser, HIGH_CONTRAST_QUERY),
        forced_colors: aqua_protocol::prefs::ForcedColors::from_state(match_pref(
            browser,
            FORCED_COLORS_QUERY,
        )),
        accent: aqua_core::Reading::NotReported,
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
