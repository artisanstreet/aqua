#[cfg(not(target_os = "linux"))]
fn main() {}

#[cfg(target_os = "linux")]
fn main() {
    use aqua_fonts_system::raster::{
        Ink, NativeGlyph, NativeRasterError, NativeRasterRequest, NativeRasterizer,
    };
    use aqua_fonts_system::testing::{FixtureFont, FontconfigFixture};
    use aqua_fonts_system::{FontDatabase, FontconfigError, Generic};
    use rustix::fs::inotify;
    use rustix::io::{read, Errno};

    #[cfg(target_env = "gnu")]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--missing-freetype")) {
        use aqua_fonts_system::raster::TextBlend;

        let mut rasterizer = NativeRasterizer::new();
        assert!(matches!(
            rasterizer.take_error(),
            Some(NativeRasterError::Library(_))
        ));
        let TextBlend::Corrected(mask) = rasterizer.blend() else {
            panic!("outline masks still need desktop coverage correction");
        };
        assert!(mask.gamma > 1.0 && mask.grayscale_enhanced_contrast > 0.0);
        assert!(!mask.subpixel_rgb && !mask.subpixel_bgr && mask.clear_type_level == 0.0);
        return;
    }

    #[cfg(target_env = "gnu")]
    {
        let broken = FontconfigFixture::new("missing-freetype").unwrap();
        std::fs::write(broken.root().join("libfreetype.so.6"), []).unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--missing-freetype")
            .env("LD_LIBRARY_PATH", broken.root())
            .status()
            .unwrap();
        assert!(child.success());
        println!("test outline_fallback_retains_grayscale_correction_without_cleartype ... ok");
    }

    let first = FontconfigFixture::new("first")
        .unwrap()
        .prefer(Generic::SansSerif, &["Article"]);
    first
        .install("article.ttf", &FixtureFont::new("Article").ascii())
        .unwrap();
    first
        .install("other.ttf", &FixtureFont::new("Other").covering(['骨']))
        .unwrap();
    let config = first.write_config().unwrap();
    unsafe {
        std::env::set_var("FONTCONFIG_FILE", &config);
        std::env::remove_var("FONTCONFIG_PATH");
        std::env::remove_var("FONTCONFIG_SYSROOT");
        std::env::remove_var("AQUA_FONT_DIRS");
    }
    let changes = inotify::init(inotify::CreateFlags::NONBLOCK).unwrap();
    inotify::add_watch(&changes, &config, inotify::WatchFlags::OPEN).unwrap();
    let mut events = [0; 512];
    let rasterizer = NativeRasterizer::new();
    assert!(read(&changes, &mut events[..]).unwrap() > 0);
    let mut database = FontDatabase::empty();
    assert!(database.load_platform_family("Article"));
    assert!(database.load_platform_generic(Generic::SansSerif));
    let fallback = database
        .load_platform_character(Generic::SansSerif, '骨')
        .unwrap()
        .unwrap();
    assert_eq!(
        database.face(fallback).unwrap().post_script_name,
        "Other-Regular"
    );
    assert_eq!(
        FontDatabase::system()
            .configured_families(Generic::SansSerif)
            .first()
            .unwrap(),
        "Article"
    );
    assert_eq!(read(&changes, &mut events[..]), Err(Errno::WOULDBLOCK));
    drop(rasterizer);
    println!("test settings_and_font_lookups_share_one_configuration_per_thread ... ok");

    let mut database = FontDatabase::empty();
    assert!(!database.load_platform_family("Invalid\0Family"));
    database.merge_system(FontDatabase::system());
    assert!(matches!(
        database.take_fontconfig_error(),
        Some(FontconfigError::InvalidFamily(_))
    ));
    assert!(!database.load_platform_family("Missing"));
    assert!(database.take_fontconfig_error().is_none());
    println!("test malformed_and_absent_families_have_distinct_outcomes ... ok");

    let second = FontconfigFixture::new("second")
        .unwrap()
        .prefer(Generic::SansSerif, &["Replacement"]);
    second
        .install("new.ttf", &FixtureFont::new("Replacement").ascii())
        .unwrap();
    let second_config = second.write_config().unwrap();
    unsafe {
        std::env::set_var("FONTCONFIG_FILE", &second_config);
    }
    let replacement = FontDatabase::system();
    assert_eq!(
        replacement
            .configured_families(Generic::SansSerif)
            .first()
            .unwrap(),
        "Replacement"
    );
    assert_eq!(replacement.face_count(), 1);
    println!("test changing_the_configuration_source_replaces_the_cached_aliases ... ok");

    std::fs::remove_file(&second_config).unwrap();
    std::fs::copy(&config, &second_config).unwrap();
    let updated = FontDatabase::system();
    assert_eq!(
        updated
            .configured_families(Generic::SansSerif)
            .first()
            .unwrap(),
        "Article"
    );
    assert_eq!(updated.face_count(), 2);
    println!("test replacing_a_configuration_in_place_invalidates_the_previous_aliases ... ok");

    std::fs::remove_file(&second_config).unwrap();
    let mut missing = FontDatabase::empty();
    assert!(!missing.load_platform_family("Article"));
    assert!(matches!(
        missing.take_fontconfig_error(),
        Some(FontconfigError::Metadata { path, source })
            if path == second_config && source.kind() == std::io::ErrorKind::NotFound
    ));
    println!("test missing_configuration_reports_its_path_and_io_failure ... ok");

    let mut rasterizer = NativeRasterizer::new();
    assert!(matches!(
        rasterizer.take_error(),
        Some(NativeRasterError::Settings(FontconfigError::Metadata { path, source }))
            if path == second_config && source.kind() == std::io::ErrorKind::NotFound
    ));
    let mut fonts = FontDatabase::empty();
    fonts.load_static(include_bytes!("fonts/spline-sans-variable.ttf"));
    let id = fonts.faces().next().unwrap().id;
    let face = fonts.face_bytes(id).unwrap();
    let request = NativeRasterRequest {
        face: &face,
        glyph_id: 0,
        size_px: 20.0,
        subpixel_x: 0.0,
        prefer_subpixel: false,
        ink: Ink::Any,
        variations: &[],
    };
    assert!(matches!(
        rasterizer.rasterize(&request),
        Some(NativeGlyph::Gray(_))
    ));
    assert!(rasterizer.take_error().is_none());
    println!("test missing_settings_keeps_freetype_available_with_the_source_error ... ok");
}
