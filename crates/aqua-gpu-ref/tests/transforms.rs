use aqua_core::geometry::Rect;
use aqua_core::Oklch;
use aqua_gpu_ref::conformance::text::{slug_assets, slug_glyph, SLUG_STORE};
use aqua_gpu_ref::raster::{draw_quad, Layer};
use aqua_gpu_ref::sprites::{draw_glyphs, draw_slug, RefTexture};
use aqua_graph::tone::{premultiplied_luminance, ToneCurve};
use aqua_graph::{Extent, GlyphInstance, Linear2, QuadInstance, SlugInstance, TextureFormat};
use aqua_protocol::TextureOp as UploadOp;

fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h }
}

fn quad(bounds: Rect, linear: Linear2) -> QuadInstance {
    QuadInstance {
        bounds,
        radius: 0.0,
        border_width: 0.0,
        fill: Oklch::from_hex("#ffffff").unwrap(),
        border_color: Oklch::TRANSPARENT,
        clip: None,
        gradient: None,
        opacity: 1.0,
        linear,
    }
}

fn alpha_sum(layer: &Layer) -> f32 {
    layer.pixels.iter().map(|pixel| pixel[3]).sum()
}

fn render_quad(instance: &QuadInstance) -> Layer {
    let mut layer = Layer::transparent(64, 64);
    draw_quad(&mut layer, instance);
    layer
}

#[test]
fn a_quarter_turn_equals_the_swapped_rectangle() {
    let turned = render_quad(&quad(
        rect(10.0, 20.0, 40.0, 10.0),
        Linear2::rotation(std::f32::consts::FRAC_PI_2),
    ));
    let swapped = render_quad(&quad(rect(25.0, 5.0, 10.0, 40.0), Linear2::IDENTITY));
    let worst = turned
        .pixels
        .iter()
        .zip(&swapped.pixels)
        .flat_map(|(a, b)| a.iter().zip(b).map(|(x, y)| (x - y).abs()))
        .fold(0.0f32, f32::max);
    assert!(worst < 2.0e-3, "worst channel difference {worst}");
}

#[test]
fn shear_and_rotation_preserve_area_and_scale_multiplies_it() {
    let base = rect(20.0, 20.0, 20.0, 12.0);
    let area = 20.0 * 12.0;
    for matrix in [
        Linear2::rotation(0.6),
        Linear2::skew(0.5, 0.0),
        Linear2::skew(0.0, -0.4).then(Linear2::rotation(1.1)),
    ] {
        let ink = alpha_sum(&render_quad(&quad(base, matrix)));
        assert!((ink - area).abs() / area < 0.02, "{matrix:?}: {ink}");
    }
    let doubled = alpha_sum(&render_quad(&quad(
        rect(25.0, 25.0, 10.0, 6.0),
        Linear2::scale(2.0, 2.0).then(Linear2::rotation(0.4)),
    )));
    assert!((doubled - area).abs() / area < 0.02, "{doubled}");
}

#[test]
fn rounded_corners_and_borders_follow_the_rotation() {
    let mut instance = quad(rect(14.0, 22.0, 36.0, 20.0), Linear2::rotation(0.8));
    instance.radius = 8.0;
    let rounded = alpha_sum(&render_quad(&instance));
    let corner_loss = (4.0 - std::f32::consts::PI) * 64.0;
    let expected = 36.0 * 20.0 - corner_loss;
    assert!(
        (rounded - expected).abs() / expected < 0.02,
        "{rounded} vs {expected}"
    );
}

fn slug_store() -> RefTexture {
    let mut texture = RefTexture::new(Extent::new(1024, 8), TextureFormat::Rgba32Float).unwrap();
    for upload in &slug_assets().uploads.textures {
        if let (UploadOp::Write { region, data }, true) = (&upload.op, upload.handle == SLUG_STORE)
        {
            texture
                .write(region.x, region.y, region.extent, data)
                .unwrap();
        }
    }
    texture
}

fn render_slug(instance: SlugInstance) -> Layer {
    let mut layer = Layer::transparent(128, 128);
    draw_slug(
        &mut layer,
        &slug_store(),
        &[instance],
        None,
        ToneCurve::EXACT,
    );
    layer
}

#[test]
fn slug_ring_ink_matches_its_analytic_area_at_every_scale_and_placement() {
    let ring = slug_assets().ring;
    let white = Oklch::from_hex("#ffffff").unwrap();
    for (ppem, placement) in [
        (24.0f32, Linear2::IDENTITY),
        (48.0, Linear2::IDENTITY),
        (48.0, Linear2::rotation(0.9)),
        (48.0, Linear2::skew(0.4, 0.0)),
        (30.0, Linear2::skew(0.0, -0.3).then(Linear2::rotation(2.0))),
    ] {
        let layer = render_slug(slug_glyph(ring, [40.0, 80.0], ppem, placement, white));
        let expected = std::f32::consts::PI * (0.5f32 * 0.5 - 0.22 * 0.22) * ppem * ppem;
        let ink = alpha_sum(&layer);
        assert!(
            (ink - expected).abs() / expected < 0.06,
            "ppem {ppem} {placement:?}: {ink} vs {expected}"
        );
    }
}

#[test]
fn slug_counter_is_empty_and_the_stroke_is_solid() {
    let ring = slug_assets().ring;
    let white = Oklch::from_hex("#ffffff").unwrap();
    let layer = render_slug(slug_glyph(
        ring,
        [10.0, 100.0],
        64.0,
        Linear2::IDENTITY,
        white,
    ));
    let centre = layer.at(10 + 32, 100 - 32);
    let stroke = layer.at(10 + 6, 100 - 32);
    assert!(centre[3] < 0.01, "{centre:?}");
    assert!(stroke[3] > 0.99, "{stroke:?}");
}

fn single_glyph(coverage: u8, tone: ToneCurve, color: &str) -> [f32; 4] {
    let mut atlas = RefTexture::new(Extent::new(1, 1), TextureFormat::R8Unorm).unwrap();
    atlas.write(0, 0, Extent::new(1, 1), &[coverage]).unwrap();
    let glyph = GlyphInstance {
        bounds: rect(0.0, 0.0, 1.0, 1.0),
        texels: rect(0.0, 0.0, 1.0, 1.0),
        color: Oklch::from_hex(color).unwrap(),
        clip: None,
        opacity: 1.0,
    };
    let mut layer = Layer::transparent(1, 1);
    draw_glyphs(&mut layer, &atlas, &[glyph], tone);
    layer.at(0, 0)
}

#[test]
fn glyph_alpha_follows_the_plan_tone_curve_in_encoded_space() {
    let native = ToneCurve::native();
    for color in ["#000000", "#ffffff", "#303030", "#dd7030"] {
        let source = Oklch::from_hex(color).unwrap();
        let luminance = premultiplied_luminance(source.to_gpu());
        for coverage in [40u8, 128, 220] {
            let fraction = f32::from(coverage) / 255.0;
            let toned = single_glyph(coverage, native, color)[3];
            let exact = single_glyph(coverage, ToneCurve::EXACT, color)[3];
            assert!(
                (toned - native.alpha(fraction, luminance)).abs() < 1.0e-5,
                "{color} {coverage}: {toned}"
            );
            assert!(
                (exact - fraction).abs() < 1.0e-5,
                "{color} {coverage}: {exact}"
            );
        }
    }
    let dark = single_glyph(128, native, "#000000")[3];
    let light = single_glyph(128, native, "#ffffff")[3];
    assert!(light > dark + 0.02, "{light} vs {dark}");
}

#[test]
fn a_glyph_run_filtered_through_an_effect_and_colour_matrix_turns_as_a_unit() {
    use aqua_gpu_ref::conformance::assets::standard_uploads;
    use aqua_gpu_ref::conformance::cases::glyph_run;
    use aqua_gpu_ref::conformance::render;
    use aqua_gpu_ref::kernels::INVERT;
    use aqua_gpu_ref::RefBackend;
    use aqua_graph::{plan_paint, ColorMatrix, CustomPassSpec, PaintCommand};
    use aqua_protocol::GpuBackend;

    let extent = Extent::new(64, 64);
    let bounds = rect(8.0, 12.0, 44.0, 28.0);
    let commands = vec![
        PaintCommand::PushColorMatrix {
            bounds,
            matrix: ColorMatrix::saturation(0.35),
        },
        PaintCommand::PushCustomEffect {
            bounds,
            spec: CustomPassSpec {
                isolate_backdrop: false,
                reference: None,
                name: INVERT.into(),
                hlsl: String::new(),
                entry: "main".into(),
                compiled: None,
                bounds,
                params: vec![0.8],
            },
        },
        glyph_run(&[
            (
                rect(11.0, 14.0, 16.0, 24.0),
                rect(0.0, 0.0, 16.0, 24.0),
                "#ee2040",
                1.0,
            ),
            (
                rect(29.0, 14.0, 16.0, 24.0),
                rect(16.0, 0.0, 16.0, 24.0),
                "#20ee40",
                0.7,
            ),
        ]),
        PaintCommand::PopCustomEffect,
        PaintCommand::PopColorMatrix,
    ];
    let mut backend = RefBackend::new();
    backend.upload(standard_uploads()).unwrap();
    let source = plan_paint(extent, Oklch::TRANSPARENT, &commands).unwrap();
    let original = render(&mut backend, &source).unwrap();
    let turn = aqua_core::Transform2D {
        a: 0.0,
        b: 1.0,
        c: -1.0,
        d: 0.0,
        tx: 64.0,
        ty: 0.0,
    };
    let rotated = plan_paint(
        extent,
        Oklch::TRANSPARENT,
        &[PaintCommand::Transformed {
            transform: turn,
            commands,
        }],
    )
    .unwrap();
    let turned = render(&mut backend, &rotated).unwrap();
    assert_ne!(turned, original);
    for (index, pixel) in original.rgba8.as_chunks::<4>().0.iter().enumerate() {
        let x = 63 - index / 64;
        let y = index % 64;
        assert_eq!(
            *pixel,
            turned.rgba8.as_chunks::<4>().0[y * 64 + x],
            "expected at {x}, {y}"
        );
    }
}

#[test]
fn a_vector_glyph_keeps_the_partial_ink_at_both_edges_of_a_narrow_clip() {
    let glyph = slug_glyph(
        slug_assets().ring,
        [10.0, 100.0],
        64.0,
        Linear2::IDENTITY,
        Oklch::from_hex("#ffffff").unwrap(),
    );
    let original = render_slug(glyph);
    let strip = render_slug(SlugInstance {
        clip: Some(rect(15.75, 62.5, 4.5, 10.75)),
        ..glyph
    });
    assert!(original.at(15, 68)[3] > 0.99);
    assert!(original.at(20, 68)[3] > 0.99);
    for y in 0..128 {
        for x in 0..128 {
            let horizontal = (x as f32 + 1.0 - 15.75).min(20.25 - x as f32);
            let vertical = (y as f32 + 1.0 - 62.5).min(73.25 - y as f32);
            let mask = horizontal.min(vertical).clamp(0.0, 1.0);
            assert_eq!(
                strip.at(x, y),
                original.at(x, y).map(|value| value * mask),
                "pixel ({x}, {y})"
            );
        }
    }
}
