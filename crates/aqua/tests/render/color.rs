use aqua::render::color::{legacy_map, shimmer, source_array, text_color};
use aqua_core::HslTextColor;

#[test]
fn shimmer_leaves_pixels_outside_the_band_untouched() {
    let base = [0.2, 0.2, 0.2, 1.0];
    let target = [1.0, 1.0, 1.0, 1.0];
    assert_eq!(shimmer(base, target, f32::NAN, 0.0, 30.0), base);
    assert_eq!(shimmer(base, target, 0.5, 0.0, 0.0), base);
    assert_eq!(shimmer(base, target, -5.0, 0.0, 30.0), base);
}

#[test]
fn shimmer_crosses_the_label_from_left_to_right_and_resets_offscreen() {
    let brightness = |x, phase| shimmer([0.0; 4], [1.0; 4], x, phase, 36.0)[0];
    assert!(brightness(0.15, 0.2) > 0.99);
    assert!(brightness(0.85, 0.2) < 0.01);
    assert!(brightness(0.15, 0.6) < 0.01);
    assert!(brightness(0.85, 0.6) > 0.99);
    for x in [0.0, 0.5, 1.0] {
        assert!(brightness(x, 0.99) < 0.01);
        assert!(brightness(x, 0.0) < 0.01);
    }
}

#[test]
fn legacy_map_is_a_bell_over_the_range() {
    let base = [0.0, 0.0, 0.0, 1.0];
    let target = [1.0, 1.0, 1.0, 1.0];
    assert_eq!(legacy_map(base, target, -0.1, 1.0)[0], 0.0);
    assert!((legacy_map(base, target, 0.5, 1.0)[0] - 1.0).abs() < 1e-6);
    assert!((legacy_map(base, target, 0.5, 0.5)[0] - 0.5).abs() < 1e-6);
}

#[test]
fn source_hues_are_degrees_and_text_colors_match() {
    let red = source_array([0.0, 1.0, 0.5, 1.0]);
    assert!(red[0] > 0.99 && red[1] < 0.01);
    let green = text_color(HslTextColor {
        hue_degrees: 120.0,
        saturation: 1.0,
        lightness: 0.5,
        alpha: 0.5,
    });
    assert!(green[1] > 0.99 && green[0] < 0.01);
    assert_eq!(green[3], 0.5);
}
