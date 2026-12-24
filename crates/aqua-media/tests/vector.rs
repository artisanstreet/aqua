use std::sync::Arc;

use aqua_core::vector::{
    Brush, Drawing, FillRule, GradientStop, PaintedPath, PathCommand, VectorSource,
};
use aqua_core::{Oklch, Point, Rect, Transform2D};
use aqua_media::vector::{rasterize, VectorBudget, VectorError};

fn rectangle(x: f32, y: f32, width: f32, height: f32) -> Vec<PathCommand> {
    vec![
        PathCommand::Move(Point::new(x, y)),
        PathCommand::Line(Point::new(x + width, y)),
        PathCommand::Line(Point::new(x + width, y + height)),
        PathCommand::Line(Point::new(x, y + height)),
        PathCommand::Close,
    ]
}

#[test]
fn gradients_holes_and_affine_paths_preserve_linear_premultiplied_color() {
    let red = Oklch::from_hex("#ff0000").unwrap();
    let blue = Oklch::from_hex("#0000ff").unwrap();
    let mut commands = rectangle(0.0, 0.0, 64.0, 64.0);
    commands.extend(rectangle(24.0, 24.0, 16.0, 16.0));
    let mut path = PaintedPath::fill(
        commands,
        Brush::Linear {
            start: Point::new(0.0, 0.0),
            end: Point::new(64.0, 0.0),
            stops: Arc::from([
                GradientStop {
                    position: 0.0,
                    color: red.with_alpha(0.5),
                },
                GradientStop {
                    position: 1.0,
                    color: blue.with_alpha(0.5),
                },
            ]),
        },
    );
    path.fill_rule = FillRule::EvenOdd;
    path.transform = Transform2D::translate(8.0, 0.0);
    let source = VectorSource::Drawing(Arc::new(Drawing {
        view_box: Rect {
            x: 0.0,
            y: 0.0,
            w: 80.0,
            h: 64.0,
        },
        paths: vec![path],
    }));
    let raster = rasterize(&source, 80, 64, VectorBudget::default()).unwrap();
    let pixel = |x: usize, y: usize| &raster.pixels[(y * 80 + x) * 4..][..4];
    assert_eq!(pixel(2, 16), &[0, 0, 0, 0]);
    assert_eq!(pixel(40, 32), &[0, 0, 0, 0]);
    let middle = pixel(40, 16);
    assert!(
        (middle[0] as i16 - 64).abs() <= 3 && (middle[2] as i16 - 64).abs() <= 3,
        "linear gradient: {middle:?}"
    );
    assert!((middle[3] as i16 - 128).abs() <= 1);
}

#[test]
fn svg_masks_full_color_and_external_resources_have_explicit_contracts() {
    let svg: Arc<str> = Arc::from(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="16"><path fill="#ff0000" d="M0 0H16V16H0Z"/><path fill="#00ff00" d="M16 0H32V16H16Z"/></svg>"##,
    );
    let raster = rasterize(
        &VectorSource::svg(svg.clone()),
        32,
        16,
        VectorBudget::default(),
    )
    .unwrap();
    assert_eq!(&raster.pixels[(8 * 32 + 8) * 4..][..4], &[255, 0, 0, 255]);
    assert_eq!(&raster.pixels[(8 * 32 + 24) * 4..][..4], &[0, 255, 0, 255]);
    let tint = Oklch::from_hex("#0000ff").unwrap().with_alpha(0.5);
    let raster = rasterize(
        &VectorSource::tinted_svg(svg, tint),
        32,
        16,
        VectorBudget::default(),
    )
    .unwrap();
    let tinted = &raster.pixels[(8 * 32 + 8) * 4..][..4];
    assert_eq!(&tinted[..2], &[0, 0]);
    assert!((tinted[2] as i16 - 128).abs() <= 1);
    assert_eq!(tinted[3], 128);
    let source = VectorSource::svg(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><image href="/etc/passwd" width="20" height="20"/></svg>"##,
    );
    assert!(matches!(
        rasterize(&source, 20, 20, VectorBudget::default()),
        Err(VectorError::ExternalResource)
    ));
    assert!(matches!(
        rasterize(
            &VectorSource::svg("invalid"),
            20,
            20,
            VectorBudget::default()
        ),
        Err(VectorError::InvalidSvg(_))
    ));
    assert!(matches!(
        rasterize(&source, 8193, 10, VectorBudget::default()),
        Err(VectorError::TooLarge)
    ));
}

#[test]
fn embedded_images_are_budgeted_before_scaling_to_the_output_rect() {
    let source = VectorSource::svg(concat!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="2" height="1">"#,
        r#"<image width="2" height="1" xlink:href="data:image/png;base64,"#,
        "iVBORw0KGgoAAAANSUhEUgAAAAQAAAACCAYAAAB/qH1jAAAAEklEQVR4nGP4z8DwHxkzoAsAAA8hD/EEN8afAAAAAElFTkSuQmCC",
        r#""/></svg>"#,
    ));
    let budget = |max_pixels| VectorBudget {
        max_pixels,
        ..VectorBudget::default()
    };
    assert!(matches!(
        rasterize(&source, 2, 1, budget(7)),
        Err(VectorError::OverBudget)
    ));
    let image = rasterize(&source, 2, 1, budget(8)).unwrap();
    let (pixels, remaining) = image.pixels.as_chunks::<4>();
    assert!(remaining.is_empty());
    assert!(pixels
        .iter()
        .all(|pixel| pixel[0] > 0 && pixel[0] == pixel[3]));
}

#[test]
fn arcs_cubic_ribbons_stroke_dashes_and_radial_fills_rasterize_geometry() {
    use aqua_core::vector::{LineCap, Stroke};
    let white = Brush::Solid(Oklch::WHITE);
    let circle = PaintedPath::fill(
        vec![
            PathCommand::Move(Point::new(48.0, 32.0)),
            PathCommand::Arc {
                radii: Point::new(16.0, 16.0),
                rotation_radians: 0.0,
                large: false,
                sweep: true,
                to: Point::new(16.0, 32.0),
            },
            PathCommand::Arc {
                radii: Point::new(16.0, 16.0),
                rotation_radians: 0.0,
                large: false,
                sweep: true,
                to: Point::new(48.0, 32.0),
            },
            PathCommand::Close,
        ],
        Brush::Radial {
            center: Point::new(32.0, 32.0),
            focal: Point::new(32.0, 32.0),
            radius: 16.0,
            stops: Arc::from([
                GradientStop {
                    position: 0.0,
                    color: Oklch::WHITE,
                },
                GradientStop {
                    position: 1.0,
                    color: Oklch::WHITE.with_alpha(0.0),
                },
            ]),
        },
    );
    let mut stroke = Stroke::new(white.clone(), 4.0);
    stroke.cap = LineCap::Butt;
    stroke.dash = vec![4.0, 4.0];
    let dashed = PaintedPath::stroke(
        vec![
            PathCommand::Move(Point::new(4.0, 56.0)),
            PathCommand::Line(Point::new(60.0, 56.0)),
        ],
        stroke,
    );
    let ribbon = PaintedPath::fill(
        vec![
            PathCommand::Move(Point::new(4.0, 4.0)),
            PathCommand::Cubic {
                first: Point::new(4.0, 12.0),
                second: Point::new(60.0, 4.0),
                to: Point::new(60.0, 12.0),
            },
            PathCommand::Line(Point::new(60.0, 16.0)),
            PathCommand::Cubic {
                first: Point::new(60.0, 8.0),
                second: Point::new(4.0, 16.0),
                to: Point::new(4.0, 8.0),
            },
            PathCommand::Close,
        ],
        white,
    );
    let source = VectorSource::Drawing(Arc::new(Drawing {
        view_box: Rect {
            x: 0.0,
            y: 0.0,
            w: 64.0,
            h: 64.0,
        },
        paths: vec![circle, dashed, ribbon],
    }));
    let result = rasterize(&source, 64, 64, VectorBudget::default()).unwrap();
    let alpha = |x: usize, y: usize| result.pixels[(y * 64 + x) * 4 + 3];
    assert!(alpha(32, 32) > 230);
    assert!(alpha(44, 32) > 20 && alpha(44, 32) < 90);
    assert_eq!(alpha(50, 32), 0);
    assert_eq!(alpha(5, 56), 255);
    assert_eq!(alpha(9, 56), 0);
    assert!(alpha(32, 10) > 200);
}

#[test]
fn curve_strokes_preserve_dash_caps_joins_and_affine_placement() {
    use aqua_core::vector::{LineCap, LineJoin, Stroke};
    use aqua_media::vector::curve_outline;
    for cap in [LineCap::Butt, LineCap::Round, LineCap::Square] {
        for join in [LineJoin::Miter, LineJoin::Round, LineJoin::Bevel] {
            let mut stroke = Stroke::new(Brush::Solid(Oklch::WHITE), 5.0);
            stroke.cap = cap;
            stroke.join = join;
            stroke.dash = vec![9.0, 5.0];
            stroke.dash_offset = 2.0;
            let mut path = PaintedPath::stroke(
                vec![
                    PathCommand::Move(Point::new(5.0, 12.0)),
                    PathCommand::Cubic {
                        first: Point::new(15.0, 2.0),
                        second: Point::new(20.0, 45.0),
                        to: Point::new(32.0, 35.0),
                    },
                    PathCommand::Line(Point::new(48.0, 10.0)),
                ],
                stroke,
            );
            path.transform = Transform2D {
                a: 0.9,
                b: 0.1,
                c: 0.15,
                d: 1.1,
                tx: 2.0,
                ty: 3.0,
            };
            let curve = curve_outline(&path, 64.0).unwrap().unwrap();
            let source = VectorSource::Drawing(Arc::new(Drawing {
                view_box: Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 64.0,
                    h: 64.0,
                },
                paths: vec![path],
            }));
            let raster = rasterize(&source, 64, 64, VectorBudget::default()).unwrap();
            let mut differences = 0;
            for y in 0..64 {
                for x in 0..64 {
                    let alpha = raster.pixels[(y * 64 + x) * 4 + 3];
                    let covered =
                        curve.coverage((x as f32 + 0.5) / 64.0, (y as f32 + 0.5) / 64.0, 64.0);
                    differences += usize::from((alpha > 127) != (covered > 0.5));
                }
            }
            assert!(
                differences <= 12,
                "{cap:?} {join:?}: {differences} silhouette differences"
            );
        }
    }
}

#[test]
fn curve_paints_match_raster_gradients_through_transforms_and_alpha() {
    use aqua_graph::slug::pack_glyph;
    use aqua_media::vector::curve_outline;
    let stops = Arc::from([
        GradientStop {
            position: 0.1,
            color: Oklch::from_srgb8(245, 50, 30, 0.3),
        },
        GradientStop {
            position: 0.4,
            color: Oklch::from_srgb8(20, 220, 80, 0.7),
        },
        GradientStop {
            position: 0.4,
            color: Oklch::from_srgb8(240, 240, 250, 0.9),
        },
        GradientStop {
            position: 0.85,
            color: Oklch::from_srgb8(30, 100, 240, 1.0),
        },
    ]);
    for brush in [
        Brush::Solid(Oklch::from_srgb8(100, 190, 240, 0.65)),
        Brush::Linear {
            start: Point::new(0.0, 0.0),
            end: Point::new(64.0, 40.0),
            stops: Arc::clone(&stops),
        },
        Brush::Radial {
            center: Point::new(32.0, 32.0),
            focal: Point::new(24.0, 27.0),
            radius: 28.0,
            stops: Arc::clone(&stops),
        },
    ] {
        let mut path = PaintedPath::fill(rectangle(2.0, 2.0, 55.0, 45.0), brush);
        path.transform = Transform2D {
            a: 0.9,
            b: 0.1,
            c: 0.12,
            d: 1.1,
            tx: 1.0,
            ty: 1.0,
        };
        let curve = curve_outline(&path, 64.0).unwrap().unwrap();
        let packed = pack_glyph(&curve, 0);
        let paint = packed[3][1] as u32;
        assert!(paint > 0);
        let source = VectorSource::Drawing(Arc::new(Drawing {
            view_box: Rect {
                x: 0.0,
                y: 0.0,
                w: 64.0,
                h: 64.0,
            },
            paths: vec![path],
        }));
        let raster = rasterize(&source, 64, 64, VectorBudget::default()).unwrap();
        for y in 0..64 {
            for x in 0..64 {
                let em = [(x as f32 + 0.5) / 64.0, (y as f32 + 0.5) / 64.0];
                if curve.coverage(em[0], em[1], 64.0) < 0.999 {
                    continue;
                }
                let sampled = aqua_graph::curve_paint::sample(|i| packed[i as usize], paint, em);
                for (channel, value) in sampled.iter().enumerate() {
                    let expected = raster.pixels[(y * 64 + x) * 4 + channel] as f32;
                    assert!(
                        (value * 255.0 - expected).abs() <= 3.0,
                        "pixel {x},{y} channel {channel}: {} vs {expected}",
                        value * 255.0
                    );
                }
            }
        }
    }
}

#[test]
fn a_large_outline_skips_the_empty_interior_without_changing_the_edges() {
    use std::cell::Cell;

    use aqua_core::vector::{LineJoin, Stroke};
    use aqua_graph::slug::{coverage, pack_glyph};
    use aqua_media::vector::curve_outline;

    let mut stroke = Stroke::new(Brush::Solid(Oklch::WHITE), 1.25);
    stroke.join = LineJoin::Round;
    let path = PaintedPath::stroke(rectangle(5.5, 2.75, 245.0, 180.0), stroke);
    let outline = curve_outline(&path, 256.0).unwrap().unwrap();
    let base = 731;
    let packed = pack_glyph(&outline, base);
    let reads = Cell::new(0);
    let fetch = |index: u32| {
        reads.set(reads.get() + 1);
        packed[(index - base) as usize]
    };
    let mut interior_reads = 0;
    let mut interior_pixels = 0;
    for y in 0..192 {
        for x in 0..256 {
            let em = [(x as f32 + 0.5) / 256.0, (y as f32 + 0.5) / 256.0];
            reads.set(0);
            let actual = coverage(fetch, base, em, 256.0);
            assert_eq!(actual, outline.coverage(em[0], em[1], 256.0), "{x}, {y}");
            if (9..247).contains(&x) && (7..179).contains(&y) {
                interior_reads += reads.get();
                interior_pixels += 1;
            }
        }
    }
    assert!(
        interior_reads <= 3 * interior_pixels,
        "{interior_reads} texture reads for {interior_pixels} empty pixels"
    );
}

#[test]
fn nested_paths_keep_their_winding_and_curves_that_cross_the_hole() {
    use aqua_graph::slug::{coverage, pack_glyph};
    use aqua_media::vector::curve_outline;

    let mut ring = rectangle(1.0, 1.0, 126.0, 94.0);
    ring.extend(rectangle(6.0, 5.0, 115.0, 84.0));
    let mut crossed = ring.clone();
    crossed.extend([
        PathCommand::Move(Point::new(3.0, 10.0)),
        PathCommand::Quadratic {
            control: Point::new(65.0, 78.0),
            to: Point::new(125.0, 24.0),
        },
        PathCommand::Line(Point::new(125.0, 32.0)),
        PathCommand::Quadratic {
            control: Point::new(65.0, 86.0),
            to: Point::new(3.0, 18.0),
        },
        PathCommand::Close,
    ]);
    for (commands, rule, center) in [
        (ring.clone(), FillRule::EvenOdd, 0.0),
        (ring, FillRule::NonZero, 1.0),
        (crossed, FillRule::EvenOdd, 1.0),
    ] {
        let mut path = PaintedPath::fill(commands, Brush::Solid(Oklch::WHITE));
        path.fill_rule = rule;
        let curve = curve_outline(&path, 128.0).unwrap().unwrap();
        let packed = pack_glyph(&curve, 0);
        let sample = |em, scale| coverage(|i| packed[i as usize], 0, em, scale);
        assert_eq!(sample([0.5, 0.375], 128.0), center);
        for scale in [24.0, 128.0, 192.0] {
            for y in 0..96 {
                for x in 0..128 {
                    let em = [(x as f32 + 0.25) / 128.0, (y as f32 + 0.75) / 128.0];
                    assert_eq!(
                        sample(em, scale),
                        curve.coverage(em[0], em[1], scale),
                        "{rule:?} at {x}, {y} and {scale} pixels per em"
                    );
                }
            }
        }
    }
}

#[test]
fn even_odd_curves_preserve_nested_holes_and_islands() {
    use aqua_graph::slug::{coverage, pack_glyph};
    use aqua_media::vector::curve_outline;
    let mut commands = rectangle(2.0, 2.0, 60.0, 60.0);
    commands.extend(rectangle(12.0, 12.0, 40.0, 40.0));
    commands.extend(rectangle(24.0, 24.0, 16.0, 16.0));
    let mut path = PaintedPath::fill(commands, Brush::Solid(Oklch::WHITE));
    path.fill_rule = FillRule::EvenOdd;
    let curve = curve_outline(&path, 64.0).unwrap().unwrap();
    let packed = pack_glyph(&curve, 0);
    for (point, expected) in [
        ([5.0, 5.0], 1.0),
        ([16.0, 16.0], 0.0),
        ([32.0, 32.0], 1.0),
        ([63.0, 32.0], 0.0),
    ] {
        assert_eq!(
            curve.coverage(point[0] / 64.0, point[1] / 64.0, 64.0),
            expected
        );
        assert_eq!(
            coverage(
                |i| packed[i as usize],
                0,
                [point[0] / 64.0, point[1] / 64.0],
                64.0
            ),
            expected
        );
    }
}
