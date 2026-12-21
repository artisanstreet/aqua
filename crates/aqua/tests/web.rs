#[path = "../src/web/text_scale.rs"]
mod text_scale;
#[path = "../src/web/viewport.rs"]
mod viewport;

use aqua_protocol::LogicalSize;
use viewport::{client_scale, Density, Viewport};

#[test]
fn a_screen_reader_targets_the_same_button_on_retina_and_software_canvases() {
    let portrait = LogicalSize::new(390.0, 844.0);
    let landscape = LogicalSize::new(816.0, 280.0);
    for density in [Density::Device, Density::Logical] {
        for (size, ratio, x, y) in [
            (portrait, 2.0, 298.5, 396.0),
            (portrait, 3.0, 298.5, 396.0),
            (landscape, 1.3125, 625.0, 235.0),
        ] {
            let viewport = Viewport::new(size, ratio, density);
            let (sx, sy) = client_scale(size, viewport.physical);
            let physical_x = (x * viewport.scale).round();
            let physical_y = (y * viewport.scale).round();
            assert!((physical_x * sx - x).abs() < 1.0);
            assert!((physical_y * sy - y).abs() < 1.0);
        }
    }
}

#[test]
fn the_root_font_size_sets_the_text_scale_in_both_directions() {
    for (css, percent) in [
        ("16px", 100),
        ("12px", 75),
        ("24px", 150),
        (" 14.4px ", 90),
        ("2px", 50),
        ("96px", 225),
        ("medium", 100),
        ("-3px", 100),
    ] {
        assert_eq!(text_scale::from_root_font(css).percent(), percent, "{css}");
    }
}
