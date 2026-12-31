#[path = "../../src/web/viewport.rs"]
mod viewport;

use aqua_graph::Extent;
use aqua_protocol::LogicalSize;
use viewport::{client_scale, Measurement, Viewport, MAX_SCALE, SOFTWARE_MAX_SCALE};

fn measured(css: LogicalSize, ratio: f64) -> Measurement {
    Measurement {
        css,
        ratio,
        pinch: 1.0,
        device: None,
        max_extent: 8192,
        max_scale: MAX_SCALE,
    }
}

fn host_extent(viewport: Viewport) -> Extent {
    let scale = viewport.scale as f32;
    Extent::new(
        (viewport.logical.width as f32 * scale).round() as u32,
        (viewport.logical.height as f32 * scale).round() as u32,
    )
}

#[test]
fn a_screen_reader_targets_the_same_button_on_retina_and_software_canvases() {
    let portrait = LogicalSize::new(390.0, 844.0);
    let landscape = LogicalSize::new(816.0, 280.0);
    for (size, ratio, x, y) in [
        (portrait, 2.0, 298.5, 396.0),
        (portrait, 3.0, 298.5, 396.0),
        (landscape, 1.3125, 625.0, 235.0),
    ] {
        let viewport = Viewport::fit(measured(size, ratio));
        let (sx, sy) = client_scale(size, viewport.physical);
        let physical_x = (x * viewport.scale).round();
        let physical_y = (y * viewport.scale).round();
        assert!((physical_x * sx - x).abs() < 1.0);
        assert!((physical_y * sy - y).abs() < 1.0);
    }
}

#[test]
fn a_fractional_canvas_uses_the_exact_device_pixel_box_the_browser_reports() {
    let css = LogicalSize::new(1906.4000244140625, 930.4000244140625);
    let viewport = Viewport::fit(Measurement {
        device: Some(Extent::new(2383, 1163)),
        ..measured(css, 1.25)
    });
    assert_eq!(viewport.physical, Extent::new(2383, 1163));
    assert_eq!(viewport.scale, 1.25);
    assert!((viewport.logical.width - css.width).abs() < 0.01);
    assert_eq!(host_extent(viewport), viewport.physical);
}

#[test]
fn a_fractional_canvas_without_a_device_box_keeps_the_host_extent_in_step() {
    let viewport = Viewport::fit(measured(LogicalSize::new(1001.3, 517.7), 1.5));
    assert_eq!(viewport.physical, Extent::new(1502, 777));
    assert_eq!(host_extent(viewport), viewport.physical);
}

#[test]
fn browser_zoom_that_keeps_the_device_box_changes_the_logical_size() {
    let device = Some(Extent::new(2000, 1000));
    let before = Viewport::fit(Measurement {
        device,
        ..measured(LogicalSize::new(1600.0, 800.0), 1.25)
    });
    let zoomed = Viewport::fit(Measurement {
        device,
        ..measured(LogicalSize::new(1333.3333740234375, 666.6666870117188), 1.5)
    });
    assert_eq!(before.physical, zoomed.physical);
    assert_eq!(zoomed.scale, 1.5);
    assert!((zoomed.logical.width - 1333.33).abs() < 0.01);
}

#[test]
fn a_stale_device_box_from_before_a_zoom_change_is_ignored() {
    let viewport = Viewport::fit(Measurement {
        device: Some(Extent::new(2000, 1000)),
        ..measured(LogicalSize::new(800.0, 400.0), 2.0)
    });
    assert_eq!(viewport.physical, Extent::new(1600, 800));
}

#[test]
fn a_three_x_display_renders_at_its_full_density() {
    let viewport = Viewport::fit(measured(LogicalSize::new(390.0, 844.0), 3.0));
    assert_eq!(viewport.scale, 3.0);
    assert_eq!(viewport.physical, Extent::new(1170, 2532));
}

#[test]
fn pinch_zoom_raises_density_so_magnified_text_stays_sharp() {
    let viewport = Viewport::fit(Measurement {
        pinch: 1.5,
        device: Some(Extent::new(780, 1688)),
        ..measured(LogicalSize::new(390.0, 844.0), 2.0)
    });
    assert_eq!(viewport.scale, 3.0);
    assert_eq!(viewport.physical, Extent::new(1170, 2532));
    assert_eq!(viewport.logical, LogicalSize::new(390.0, 844.0));
}

#[test]
fn density_shrinks_to_keep_a_huge_canvas_within_the_texture_limit() {
    let viewport = Viewport::fit(Measurement {
        pinch: 4.0,
        ..measured(LogicalSize::new(3000.0, 1500.0), 2.0)
    });
    assert!(viewport.physical.width <= 8192);
    assert!(viewport.physical.height <= 8192);
    assert_eq!(host_extent(viewport), viewport.physical);
}

#[test]
fn a_software_canvas_caps_density_at_one_x_on_a_three_x_display() {
    let viewport = Viewport::fit(Measurement {
        max_scale: SOFTWARE_MAX_SCALE,
        ..measured(LogicalSize::new(390.0, 844.0), 3.0)
    });
    assert_eq!(viewport.scale, 1.0);
    assert_eq!(viewport.physical, Extent::new(390, 844));
    assert_eq!(viewport.logical, LogicalSize::new(390.0, 844.0));
}
