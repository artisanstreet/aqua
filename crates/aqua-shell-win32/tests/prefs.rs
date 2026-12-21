#![cfg(windows)]

use aqua_core::Reading;
use aqua_protocol::prefs::{ForcedColors, PrefState, PreferenceSource, SystemPrefs};
use aqua_shell_win32::prefs;

fn only(name: &'static str, value: &'static str) -> impl Fn(&str) -> Option<String> {
    move |asked| (asked == name).then(|| value.to_owned())
}

#[test]
fn an_override_changes_only_its_own_preference_and_keeps_the_system_values() {
    let system = prefs::query_with(|_| None);
    assert_eq!(system.source, PreferenceSource::WindowsSystem);
    let overridden = prefs::query_with(only("AQUA_PREF_REDUCED_MOTION", "1"));
    assert_eq!(overridden.reduce_motion, PrefState::On);
    assert_eq!(overridden.source, PreferenceSource::EnvOverride);
    assert_eq!(
        overridden,
        SystemPrefs {
            reduce_motion: PrefState::On,
            source: PreferenceSource::EnvOverride,
            ..system
        }
    );
}

#[test]
fn high_contrast_is_reported_as_forced_colours_with_the_system_palette() {
    let system = prefs::query_with(|_| None);
    match (&system.high_contrast, &system.forced_colors) {
        (PrefState::On, ForcedColors::On { palette, .. }) => {
            assert!(matches!(palette, Reading::Reported(_)), "{system:?}")
        }
        (PrefState::Off, ForcedColors::Off) => {}
        other => panic!("high contrast and forced colours disagree: {other:?}"),
    }
}

#[test]
fn the_accent_colour_comes_from_the_personalisation_settings() {
    let system = prefs::query_with(|_| None);
    assert!(matches!(system.accent, Reading::Reported(_)), "{system:?}");
}
