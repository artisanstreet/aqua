use std::time::Duration;

use aqua_shell_uikit::model::display::RefreshRate;

#[test]
fn display_links_fit_the_screen_without_capping_the_monitor_refresh_rate() {
    for (hz, range) in [
        (30, 30.0..=30.0),
        (60, 60.0..=60.0),
        (90, 60.0..=90.0),
        (120, 60.0..=120.0),
        (144, 60.0..=120.0),
    ] {
        let screen = RefreshRate::reported(hz).unwrap();
        assert_eq!(screen.interval(), Duration::from_secs(1) / hz as u32);
        assert_eq!(screen.interactive(), range);
    }
    assert!(RefreshRate::reported(0).is_none());
    assert!(RefreshRate::reported(-1).is_none());
}
