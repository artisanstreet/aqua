#[path = "../src/web/picker.rs"]
mod picker;
#[path = "../src/web/uri_list.rs"]
mod uri_list;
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
fn file_filters_become_the_extensions_the_browser_offers() {
    assert_eq!(
        picker::accepted(["PNG", ".jpg", " gif ", "png", ""]),
        [".png", ".jpg", ".gif"]
    );
    assert!(picker::accepted(["txt", "*"]).is_empty());
}

#[test]
fn files_of_a_picked_folder_are_named_relative_to_it() {
    assert_eq!(
        picker::split_root("photos/2026/summer/a b.png"),
        Some(("photos", "2026/summer/a b.png"))
    );
}

#[test]
fn a_dropped_link_list_keeps_its_addresses_and_loses_its_comments() {
    assert_eq!(
        uri_list::urls("# Aqua\r\nhttps://a.example/x#top\r\n\r\nhttps://b.example/\r\n"),
        ["https://a.example/x#top", "https://b.example/"]
    );
}

#[test]
fn folder_pickers_do_not_expose_unrooted_or_outside_files() {
    for path in [
        "",
        "a.png",
        "photos/",
        "photos//a.png",
        "/a.png",
        "photos/../a.png",
        "./a.png",
    ] {
        assert_eq!(picker::split_root(path), None);
    }
}

#[path = "web/notifications/active.rs"]
mod active;
