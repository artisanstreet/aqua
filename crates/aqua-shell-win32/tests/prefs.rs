#![cfg(windows)]

use aqua_protocol::prefs::{PrefState, PreferenceSource, SystemPrefs};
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
