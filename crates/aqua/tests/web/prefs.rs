#[path = "../../src/web/prefs/color.rs"]
mod color;

use aqua_core::Srgba8;
use color::computed_color;

#[test]
fn an_unsupported_system_keyword_does_not_reuse_the_previous_palette_entry() {
    let actual = "rgb(6, 155, 245)";
    assert_eq!(
        computed_color("ButtonText", "buttontext", actual),
        Some(Srgba8::new(6, 155, 245, 255))
    );
    assert_eq!(computed_color("AccentColor", "buttontext", actual), None);
    assert_eq!(computed_color("AccentColor", "", "rgb(0, 0, 0)"), None);
}

#[test]
fn translucent_system_colours_preserve_alpha_and_reject_invalid_channels() {
    let read = |rgb| computed_color("Highlight", "highlight", rgb);
    assert_eq!(
        read("rgba(6, 155, 245, 0.5)"),
        Some(Srgba8::new(6, 155, 245, 128))
    );
    assert_eq!(read("rgba(NaN, 155, 245, 0.5)"), None);
    assert_eq!(read("rgb(6, 155)"), None);
}
