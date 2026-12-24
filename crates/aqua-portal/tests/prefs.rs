#![cfg(target_os = "linux")]

mod support;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::channel;
use std::sync::Arc;
use std::time::{Duration, Instant};

use aqua_core::{Reading, Srgba8};
use aqua_portal::prefs::{Preferences, STARTUP_TIMEOUT};
use aqua_protocol::prefs::{
    DesktopText, FontHinting, FontSmoothing, PrefState, PreferenceSource, SubpixelOrder, TextScale,
};
use aqua_protocol::ColorScheme;
use support::{desktop, Desktop, Setting, PORTAL_PATH, WAIT};

const APPEARANCE: &str = "org.freedesktop.appearance";
const GNOME: &str = "org.gnome.desktop.interface";
const KDE: &str = "org.kde.kdeglobals.General";

fn quiet() -> aqua_portal::Wake {
    Arc::new(|| {})
}

fn started_and_settled(
    bus: &aqua_portal::testing::PrivateBus,
    wake: aqua_portal::Wake,
) -> Preferences {
    let preferences = Preferences::start_on(&bus.bus(), wake);
    assert!(
        preferences.wait_settled(WAIT),
        "preferences settled within timeout"
    );
    preferences
}

#[test]
fn dark_color_scheme_maps_to_dark_theme_and_portal_source() {
    let Some(bus) = support::bus() else { return };
    let (_portal, _) = desktop(
        &bus,
        Desktop {
            settings: Some(vec![
                (APPEARANCE, "color-scheme", Setting::Unsigned(1)),
                (APPEARANCE, "contrast", Setting::Unsigned(1)),
                (GNOME, "text-scaling-factor", Setting::Float(1.25)),
            ]),
            ..Desktop::default()
        },
    );
    let prefs = started_and_settled(&bus, quiet()).system();
    assert_eq!(prefs.theme, ColorScheme::Dark);
    assert_eq!(prefs.high_contrast, PrefState::On);
    assert_eq!(prefs.text_scale, TextScale::from_percent(125));
    assert_eq!(prefs.reduce_transparency, PrefState::Unknown);
    assert_eq!(prefs.source, PreferenceSource::Portal);
}

#[test]
fn reduced_motion_falls_back_to_gnome_enable_animations() {
    let Some(bus) = support::bus() else { return };
    let (_portal, _) = desktop(
        &bus,
        Desktop {
            settings: Some(vec![
                (APPEARANCE, "color-scheme", Setting::Unsigned(2)),
                (GNOME, "enable-animations", Setting::Bool(false)),
            ]),
            ..Desktop::default()
        },
    );
    let prefs = started_and_settled(&bus, quiet()).system();
    assert_eq!(prefs.theme, ColorScheme::Light);
    assert_eq!(prefs.reduce_motion, PrefState::On);
    assert_eq!(prefs.high_contrast, PrefState::Unknown);
}

#[test]
fn a_setting_change_signal_wakes_once_per_effective_change_and_updates_the_preferences() {
    let Some(bus) = support::bus() else { return };
    let (portal, _) = desktop(
        &bus,
        Desktop {
            settings: Some(vec![(APPEARANCE, "color-scheme", Setting::Unsigned(2))]),
            ..Desktop::default()
        },
    );
    let wakes = Arc::new(AtomicUsize::new(0));
    let (woken, wake_seen) = channel();
    let counter = wakes.clone();
    let preferences = started_and_settled(
        &bus,
        Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            let _ = woken.send(());
        }),
    );
    wake_seen
        .recv_timeout(WAIT)
        .expect("initial ReadAll wakes the loop once");
    assert_eq!(preferences.system().theme, ColorScheme::Light);
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
    let change = |namespace: &str, key: &str, value: Setting| {
        portal.emit(
            PORTAL_PATH,
            "org.freedesktop.portal.Settings",
            "SettingChanged",
            &(namespace, key, value.value()),
        )
    };
    change("org.example.unrelated", "anything", Setting::Unsigned(9));
    change(APPEARANCE, "color-scheme", Setting::Unsigned(2));
    change(APPEARANCE, "color-scheme", Setting::Unsigned(1));
    wake_seen
        .recv_timeout(WAIT)
        .expect("the change wakes the loop");
    assert_eq!(preferences.system().theme, ColorScheme::Dark);
    assert_eq!(wakes.load(Ordering::SeqCst), 2);
    change(APPEARANCE, "reduced-motion", Setting::Unsigned(1));
    wake_seen
        .recv_timeout(WAIT)
        .expect("the second change wakes the loop");
    assert_eq!(preferences.system().reduce_motion, PrefState::On);
    assert_eq!(wakes.load(Ordering::SeqCst), 3);
}

#[test]
fn missing_portal_returns_fallback_prefs_within_the_startup_timeout() {
    let Some(bus) = support::bus() else { return };
    let started = Instant::now();
    let preferences = Preferences::start_on(&bus.bus(), quiet());
    assert!(
        started.elapsed() < Duration::from_millis(10),
        "start_on must not block the UI thread: {:?}",
        started.elapsed()
    );
    assert_eq!(preferences.system().source, PreferenceSource::Fallback);
    assert_eq!(preferences.system().theme, ColorScheme::Unknown);
    assert!(preferences.wait_settled(WAIT));
    assert!(started.elapsed() < Duration::from_millis(350));
    assert_eq!(preferences.system().source, PreferenceSource::Fallback);
    assert_eq!(preferences.system().theme, ColorScheme::Unknown);
}

#[test]
fn a_hung_settings_portal_falls_back_within_the_startup_timeout() {
    let Some(bus) = support::bus() else { return };
    let (_portal, _) = desktop(
        &bus,
        Desktop {
            settings: Some(vec![(APPEARANCE, "color-scheme", Setting::Unsigned(1))]),
            hung_settings: true,
            ..Desktop::default()
        },
    );
    let started = Instant::now();
    let preferences = Preferences::start_on(&bus.bus(), quiet());
    let ui_elapsed = started.elapsed();
    assert!(
        ui_elapsed < Duration::from_millis(10),
        "start_on blocked the UI thread for {ui_elapsed:?}"
    );
    assert_eq!(preferences.system().source, PreferenceSource::Fallback);
    assert!(preferences.wait_settled(WAIT));
    let settled_elapsed = started.elapsed();
    assert!(settled_elapsed >= STARTUP_TIMEOUT, "{settled_elapsed:?}");
    assert!(
        settled_elapsed < Duration::from_millis(450),
        "{settled_elapsed:?}"
    );
    assert_eq!(preferences.system().source, PreferenceSource::Fallback);
}

#[test]
fn delayed_portal_does_not_stall_startup_and_preserves_early_setting_changes() {
    let Some(bus) = support::bus() else { return };
    let delay = Duration::from_millis(150);
    let (portal, _) = desktop(
        &bus,
        Desktop {
            settings: Some(vec![
                (APPEARANCE, "color-scheme", Setting::Unsigned(2)),
                (APPEARANCE, "contrast", Setting::Unsigned(1)),
            ]),
            delay_settings: Some(delay),
            ..Desktop::default()
        },
    );
    let (woken, wake_seen) = channel();
    let started = Instant::now();
    let preferences = Preferences::start_on(
        &bus.bus(),
        Arc::new(move || {
            let _ = woken.send(());
        }),
    );
    let ui_elapsed = started.elapsed();
    assert!(
        ui_elapsed < Duration::from_millis(10),
        "delayed portal stalled startup for {ui_elapsed:?}"
    );
    assert_eq!(preferences.system().source, PreferenceSource::Fallback);

    // Wait briefly so the worker subscribes to SettingChanged while ReadAll is still delayed.
    std::thread::sleep(Duration::from_millis(30));
    portal.emit(
        PORTAL_PATH,
        "org.freedesktop.portal.Settings",
        "SettingChanged",
        &(APPEARANCE, "color-scheme", Setting::Unsigned(1).value()),
    );
    wake_seen
        .recv_timeout(WAIT)
        .expect("early SettingChanged wakes the loop before ReadAll completes");
    assert_eq!(preferences.system().theme, ColorScheme::Dark);

    assert!(preferences.wait_settled(WAIT));
    let prefs = preferences.system();
    // Early SettingChanged (Dark) must not be overwritten by the delayed ReadAll (Light),
    // while unrelated ReadAll keys (contrast) are still merged.
    assert_eq!(prefs.theme, ColorScheme::Dark);
    assert_eq!(prefs.high_contrast, PrefState::On);
    assert_eq!(prefs.source, PreferenceSource::Portal);
}

#[test]
fn the_double_click_interval_follows_the_gnome_and_kde_settings() {
    let Some(bus) = support::bus() else { return };
    let (_gnome, _) = desktop(
        &bus,
        Desktop {
            settings: Some(vec![(
                "org.gnome.desktop.peripherals.mouse",
                "double-click",
                Setting::Signed(250),
            )]),
            ..Desktop::default()
        },
    );
    let gnome = started_and_settled(&bus, quiet()).click_settings();
    assert_eq!(gnome.interval(), Duration::from_millis(250));

    let Some(kde_bus) = support::bus() else {
        return;
    };
    let (_kde, _) = desktop(
        &kde_bus,
        Desktop {
            settings: Some(vec![(
                "org.kde.kdeglobals.KDE",
                "DoubleClickInterval",
                Setting::Text("600"),
            )]),
            ..Desktop::default()
        },
    );
    let kde = started_and_settled(&kde_bus, quiet()).click_settings();
    assert_eq!(kde.interval(), Duration::from_millis(600));
}

const KDE_GENERAL: &str = "org.kde.kdeglobals.General";

fn desktop_text(settings: Vec<(&'static str, &'static str, Setting)>) -> Option<DesktopText> {
    let bus = support::bus()?;
    let (_portal, _) = desktop(
        &bus,
        Desktop {
            settings: Some(settings),
            ..Desktop::default()
        },
    );
    Some(started_and_settled(&bus, quiet()).text())
}

#[test]
fn gnome_subpixel_text_settings_reach_the_text_rasterizer() {
    let Some(text) = desktop_text(vec![
        (GNOME, "font-antialiasing", Setting::Text("rgba")),
        (GNOME, "font-rgba-order", Setting::Text("bgr")),
        (GNOME, "font-hinting", Setting::Text("slight")),
    ]) else {
        return;
    };
    assert_eq!(
        text,
        DesktopText {
            smoothing: FontSmoothing::Subpixel(SubpixelOrder::Bgr),
            hinting: FontHinting::Slight,
        }
    );
}

#[test]
fn kde_text_settings_reach_the_text_rasterizer() {
    let Some(text) = desktop_text(vec![
        (KDE_GENERAL, "XftAntialias", Setting::Bool(true)),
        (KDE_GENERAL, "XftSubPixel", Setting::Text("rgb")),
        (KDE_GENERAL, "XftHintStyle", Setting::Text("hintfull")),
    ]) else {
        return;
    };
    assert_eq!(
        text,
        DesktopText {
            smoothing: FontSmoothing::Subpixel(SubpixelOrder::Rgb),
            hinting: FontHinting::Full,
        }
    );
}

#[test]
fn kde_antialiasing_off_wins_over_its_subpixel_order() {
    let Some(text) = desktop_text(vec![
        (KDE_GENERAL, "XftSubPixel", Setting::Text("rgb")),
        (KDE_GENERAL, "XftAntialias", Setting::Bool(false)),
    ]) else {
        return;
    };
    assert_eq!(text.smoothing, FontSmoothing::Off);
}

#[test]
fn a_desktop_without_text_settings_leaves_them_to_fontconfig() {
    let Some(text) = desktop_text(vec![(APPEARANCE, "color-scheme", Setting::Unsigned(1))]) else {
        return;
    };
    assert_eq!(text, DesktopText::default());
}

fn preferences(settings: Vec<(&'static str, &'static str, Setting)>) -> Option<Preferences> {
    let bus = support::bus()?;
    let (portal, _) = desktop(
        &bus,
        Desktop {
            settings: Some(settings),
            ..Desktop::default()
        },
    );
    let preferences = started_and_settled(&bus, quiet());
    drop(portal);
    Some(preferences)
}

#[test]
fn an_override_changes_only_its_own_preference_and_keeps_the_desktop_values() {
    let Some(preferences) = preferences(vec![
        (APPEARANCE, "color-scheme", Setting::Unsigned(1)),
        (APPEARANCE, "contrast", Setting::Unsigned(1)),
        (GNOME, "text-scaling-factor", Setting::Float(1.5)),
    ]) else {
        return;
    };
    let overridden =
        preferences.query_with(|name| (name == "AQUA_PREF_REDUCED_MOTION").then(|| "1".to_owned()));
    assert_eq!(overridden.reduce_motion, PrefState::On);
    assert_eq!(overridden.source, PreferenceSource::EnvOverride);
    assert_eq!(overridden.theme, ColorScheme::Dark);
    assert_eq!(overridden.high_contrast, PrefState::On);
    assert_eq!(overridden.text_scale, TextScale::from_percent(150));
}

#[test]
fn a_larger_kde_general_font_scales_text() {
    let Some(larger) = preferences(vec![(
        KDE,
        "font",
        Setting::Text("Noto Sans,13,-1,5,400,0,0,0,0,0,0,0,0,0,0,1"),
    )]) else {
        return;
    };
    assert_eq!(larger.system().text_scale, TextScale::from_percent(130));
    let Some(pixel_sized) = preferences(vec![(
        KDE,
        "font",
        Setting::Text("Noto Sans,-1,16,5,400,0,0,0,0,0,0,0,0,0,0,1"),
    )]) else {
        return;
    };
    assert_eq!(pixel_sized.system().text_scale, TextScale::NORMAL);
}

#[test]
fn the_accent_colour_follows_the_portal_and_falls_back_to_kde() {
    let blue = Srgba8::new(61, 174, 233, 255);
    let Some(portal) = preferences(vec![
        (
            APPEARANCE,
            "accent-color",
            Setting::Triple(61.0 / 255.0, 174.0 / 255.0, 233.0 / 255.0),
        ),
        (KDE, "AccentColor", Setting::Text("1,2,3")),
    ]) else {
        return;
    };
    assert_eq!(portal.system().accent, Reading::Reported(blue));
    let Some(unset) = preferences(vec![
        (
            APPEARANCE,
            "accent-color",
            Setting::Triple(-1.0, -1.0, -1.0),
        ),
        (KDE, "AccentColor", Setting::Text("61,174,233")),
    ]) else {
        return;
    };
    assert_eq!(unset.system().accent, Reading::NotReported);
    let Some(kde) = preferences(vec![(KDE, "AccentColor", Setting::Text("61,174,233"))]) else {
        return;
    };
    assert_eq!(kde.system().accent, Reading::Reported(blue));
}

#[test]
fn kde_accent_colours_reject_trailing_channels_instead_of_publishing_a_partial_colour() {
    let Some(kde) = preferences(vec![(
        KDE,
        "AccentColor",
        Setting::Text("61,174,233,255,12"),
    )]) else {
        return;
    };
    assert_eq!(kde.system().accent, Reading::NotReported);
}
