#[path = "web/prefs.rs"]
mod prefs;

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
#[path = "web/pacing.rs"]
mod pacing;
#[path = "../src/web/picker.rs"]
mod picker;
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
#[path = "web/pressure.rs"]
mod pressure;
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
#[path = "web/switches.rs"]
mod switches;
#[path = "../src/web/text_scale.rs"]
mod text_scale;
#[path = "../src/web/uri_list.rs"]
mod uri_list;
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
#[path = "web/viewport.rs"]
mod viewport;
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

#[test]
fn the_root_font_size_sets_the_text_scale_in_both_directions() {
    for (css, percent) in [
        ("16px", 100),
        ("12px", 75),
        ("24px", 150),
        (" 14.4px ", 90),
        ("2px", 50),
        ("96px", 400),
        ("medium", 100),
        ("-3px", 100),
    ] {
        assert_eq!(text_scale::from_root_font(css).percent(), percent, "{css}");
    }
}

#[path = "web/keys.rs"]
mod keys;

#[path = "web/pointer.rs"]
mod pointer;

#[path = "web/access_model.rs"]
mod access_model;

#[path = "web/ime.rs"]
mod ime;

#[path = "web/insets.rs"]
mod insets;
#[path = "web/notifications/active.rs"]
mod active;
