use std::sync::Arc;

use aqua::render::lower::Lowering;
use aqua::ui::Text;
use aqua::UiApp;
use aqua_core::geometry::{CornerRadii, Insets, Rect};
use aqua_core::scene::{DisplayItem, HslaShadowLayer, ShadowLayer};
use aqua_core::triangle_mesh::{MeshStyle, MeshVertex, TriangleMesh};
use aqua_core::vector::{FillRule, PathCommand, PathPaint, VectorPath, VectorSource};
use aqua_core::{BackgroundPaint, Hsla, Oklch, Point, Size, Transform2D};
use aqua_scene::Scene;
use aqua_text::{SharedFonts, SharedRuns};
use aqua_transport::{LowerContext, Lowered};

use crate::support::{self, Frame, Painter};

const SIZE: Size = Size { w: 64.0, h: 48.0 };

fn red() -> Oklch {
    Oklch::from_srgb8(255, 0, 0, 1.0)
}

fn scene_of(items: Vec<DisplayItem>) -> Scene {
    let mut scene = Scene::new();
    items.into_iter().for_each(|item| {
        scene.insert(item);
    });
    scene
}

fn painters() -> Vec<Painter> {
    let fonts = SharedFonts::new();
    let runs = SharedRuns::new();
    support::painters(&fonts, &runs)
}

fn paint(painter: &mut Painter, items: Vec<DisplayItem>) -> Frame {
    let frame = painter.paint(&scene_of(items), SIZE, 1.0);
    assert!(
        painter.report.skipped.is_empty(),
        "{}: {:?}",
        painter.label,
        painter.report.skipped
    );
    frame
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h }
}

fn quad(bounds: Rect, corners: CornerRadii) -> DisplayItem {
    DisplayItem::Quad {
        bounds,
        corners,
        fill: red(),
        border_widths: Insets::uniform(0.0),
        border_color: Oklch::TRANSPARENT,
        dashed: false,
    }
}

#[test]
fn per_corner_radii_round_only_the_requested_corners() {
    let corners = CornerRadii {
        top_left: 14.0,
        top_right: 0.0,
        bottom_right: 0.0,
        bottom_left: 0.0,
    };
    for mut painter in painters() {
        let frame = paint(
            &mut painter,
            vec![quad(rect(8.0, 8.0, 48.0, 32.0), corners)],
        );
        assert!(
            frame.pixel(9, 9)[3] < 40,
            "{}: rounded corner",
            painter.label
        );
        assert!(
            frame.pixel(54, 9)[3] > 215,
            "{}: square corner",
            painter.label
        );
        assert!(
            frame.pixel(9, 38)[3] > 215,
            "{}: square corner",
            painter.label
        );
        assert!(
            frame.pixel(54, 38)[3] > 215,
            "{}: square corner",
            painter.label
        );
        assert!(
            frame.pixel(32, 24)[3] > 250,
            "{}: seams stay closed",
            painter.label
        );
    }
}

#[test]
fn inset_shadows_darken_the_inside_of_the_edges_only() {
    let layer = ShadowLayer {
        dx: 0.0,
        dy: 0.0,
        blur: 10.0,
        spread: 0.0,
        inset: true,
        color: Oklch::BLACK,
    };
    for mut painter in painters() {
        let frame = paint(
            &mut painter,
            vec![
                DisplayItem::Quad {
                    bounds: rect(8.0, 8.0, 48.0, 32.0),
                    corners: CornerRadii::uniform(0.0),
                    fill: Oklch::WHITE,
                    border_widths: Insets::uniform(0.0),
                    border_color: Oklch::TRANSPARENT,
                    dashed: false,
                },
                DisplayItem::Shadow {
                    bounds: rect(8.0, 8.0, 48.0, 32.0),
                    corners: CornerRadii::uniform(0.0),
                    layer,
                },
            ],
        );
        let edge = frame.pixel(9, 24)[0];
        let centre = frame.pixel(32, 24)[0];
        assert!(edge < 200, "{}: edge {edge}", painter.label);
        assert!(
            centre > edge + 40,
            "{}: centre {centre} edge {edge}",
            painter.label
        );
        assert_eq!(
            frame.pixel(4, 24)[3],
            0,
            "{}: nothing outside",
            painter.label
        );
        assert_eq!(
            frame.pixel(60, 24)[3],
            0,
            "{}: nothing outside",
            painter.label
        );
    }
}

#[test]
fn inset_shadow_tracks_the_rounded_hole_and_never_doubles_alpha_at_its_corners() {
    let bounds = rect(8.0, 8.0, 48.0, 32.0);
    let corners = CornerRadii {
        top_left: 14.0,
        bottom_right: 14.0,
        ..CornerRadii::default()
    };
    for mut painter in painters() {
        for blur in [0.0, 3.0] {
            let shadow = |dx| DisplayItem::Shadow {
                bounds,
                corners,
                layer: ShadowLayer {
                    dx,
                    dy: 4.0,
                    blur,
                    spread: 2.0,
                    inset: true,
                    color: Oklch::BLACK.with_alpha(0.5),
                },
            };
            let frame = paint(&mut painter, vec![shadow(4.0)]);
            assert!(frame.pixel(15, 15)[3] > 100, "{}", painter.label);
            assert!(frame.pixel(19, 19)[3] < 16, "{}", painter.label);
            assert_eq!(frame.pixel(9, 9)[3], 0, "{}", painter.label);
            assert!(frame.pixels().all(|p| p[3] <= 129), "{}", painter.label);
            let shifted = paint(&mut painter, vec![shadow(64.0)]);
            assert!(shifted.pixel(32, 24)[3] >= 126, "{}", painter.label);
            assert_eq!(shifted.pixel(56, 24)[3], 0, "{}", painter.label);
        }
    }
}

#[test]
fn encoded_inset_shadow_matches_the_native_one_in_shape() {
    let layer = HslaShadowLayer {
        dx: 0.0,
        dy: 0.0,
        blur: 10.0,
        spread: 0.0,
        inset: true,
        color: Hsla {
            h: 0.0,
            s: 0.0,
            l: 0.0,
            a: 1.0,
        },
    };
    for mut painter in painters() {
        let frame = paint(
            &mut painter,
            vec![
                DisplayItem::BackgroundPaint {
                    bounds: rect(8.0, 8.0, 48.0, 32.0),
                    corners: CornerRadii::uniform(6.0),
                    background: BackgroundPaint::Solid(Hsla {
                        h: 0.0,
                        s: 0.0,
                        l: 1.0,
                        a: 1.0,
                    }),
                },
                DisplayItem::HslaShadow {
                    bounds: rect(8.0, 8.0, 48.0, 32.0),
                    corners: CornerRadii::uniform(6.0),
                    layer,
                },
            ],
        );
        assert!(
            frame.pixel(32, 24)[0] > frame.pixel(10, 24)[0] + 60,
            "{}",
            painter.label
        );
        assert_eq!(frame.pixel(3, 3)[3], 0, "{}", painter.label);
    }
}

#[test]
fn dashed_borders_leave_gaps_along_straight_edges() {
    for mut painter in painters() {
        let frame = paint(
            &mut painter,
            vec![DisplayItem::Quad {
                bounds: rect(4.0, 4.0, 56.0, 40.0),
                corners: CornerRadii::uniform(4.0),
                fill: Oklch::TRANSPARENT,
                border_widths: Insets::uniform(2.0),
                border_color: red(),
                dashed: true,
            }],
        );
        let row: Vec<u8> = (14..50).map(|x| frame.pixel(x, 5)[3]).collect();
        let solid = row.iter().filter(|alpha| **alpha > 200).count();
        let empty = row.iter().filter(|alpha| **alpha < 20).count();
        assert!(solid >= 8 && empty >= 6, "{}: {row:?}", painter.label);
        assert_eq!(
            frame.pixel(32, 24)[3],
            0,
            "{}: interior stays clear",
            painter.label
        );
    }
}

#[test]
fn uneven_borders_draw_each_side_at_its_own_width() {
    for mut painter in painters() {
        let frame = paint(
            &mut painter,
            vec![DisplayItem::Quad {
                bounds: rect(4.0, 4.0, 56.0, 40.0),
                corners: CornerRadii::uniform(0.0),
                fill: Oklch::TRANSPARENT,
                border_widths: Insets {
                    left: 6.0,
                    top: 2.0,
                    right: 0.0,
                    bottom: 4.0,
                },
                border_color: red(),
                dashed: false,
            }],
        );
        assert!(frame.pixel(8, 24)[3] > 200, "{}: left", painter.label);
        assert!(
            frame.pixel(12, 24)[3] < 20,
            "{}: left ends at six",
            painter.label
        );
        assert!(frame.pixel(30, 5)[3] > 200, "{}: top", painter.label);
        assert!(
            frame.pixel(30, 8)[3] < 20,
            "{}: top ends at two",
            painter.label
        );
        assert!(frame.pixel(30, 41)[3] > 200, "{}: bottom", painter.label);
        assert!(
            frame.pixel(58, 24)[3] < 20,
            "{}: no right border",
            painter.label
        );
    }
}

#[test]
fn transforms_translate_and_scale_every_primitive_under_them() {
    let transform = Transform2D::scale(2.0, 2.0).then(Transform2D::translate(10.0, 4.0));
    for mut painter in painters() {
        let frame = paint(
            &mut painter,
            vec![
                DisplayItem::PushTransform(transform),
                quad(rect(0.0, 0.0, 10.0, 8.0), CornerRadii::uniform(0.0)),
                DisplayItem::PopTransform,
            ],
        );
        assert!(frame.pixel(11, 5)[3] > 250, "{}", painter.label);
        assert!(frame.pixel(29, 19)[3] > 250, "{}", painter.label);
        assert_eq!(frame.pixel(5, 5)[3], 0, "{}", painter.label);
        assert_eq!(frame.pixel(32, 5)[3], 0, "{}", painter.label);
    }
}

#[test]
fn rotated_quads_are_rotated_exactly_and_not_reported_as_approximated() {
    let transform = Transform2D {
        a: 0.8,
        b: 0.6,
        c: -0.6,
        d: 0.8,
        tx: 20.0,
        ty: 10.0,
    };
    for mut painter in painters() {
        let frame = paint(
            &mut painter,
            vec![
                DisplayItem::PushTransform(transform),
                quad(rect(0.0, 0.0, 10.0, 8.0), CornerRadii::uniform(0.0)),
                DisplayItem::PopTransform,
            ],
        );
        assert_eq!(painter.report.approximated, 0, "{}", painter.label);
        assert!(frame.pixel(21, 16)[3] > 250, "{}: center", painter.label);
        assert!(frame.pixel(24, 18)[3] > 250, "{}: inside", painter.label);
        assert_eq!(
            frame.pixel(16, 11)[3],
            0,
            "{}: the old bounding box corner",
            painter.label
        );
    }
}

#[test]
fn svg_vectors_paths_and_meshes_reach_the_surface() {
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 8 8\"><rect width=\"8\" height=\"8\" fill=\"#ff0000\"/></svg>";
    let path = VectorPath {
        commands_local: vec![
            PathCommand::Move(Point::new(0.0, 0.0)),
            PathCommand::Line(Point::new(16.0, 0.0)),
            PathCommand::Line(Point::new(16.0, 16.0)),
            PathCommand::Line(Point::new(0.0, 16.0)),
            PathCommand::Close,
        ],
        origin_window_logical: Point::new(40.0, 4.0),
        element_transform: Transform2D::IDENTITY,
        style: PathPaint::Fill {
            rule: FillRule::NonZero,
        },
        background: BackgroundPaint::Solid(Hsla {
            h: 2.0 / 3.0,
            s: 1.0,
            l: 0.5,
            a: 1.0,
        }),
    };
    let corner =
        |x: f32, y: f32| MeshVertex::new([x, y, 0.0], [0.0, 0.0, 1.0], Some([0.0, 1.0, 0.0]));
    let mesh = Arc::new(TriangleMesh::new(vec![
        corner(-1.0, -1.0),
        corner(1.0, -1.0),
        corner(1.0, 1.0),
    ]));
    let identity = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let mut projection = identity;
    projection[2][2] = -0.5;
    projection[3][2] = 0.5;
    for mut painter in painters() {
        let frame = paint(
            &mut painter,
            vec![
                DisplayItem::Vector {
                    bounds: rect(2.0, 2.0, 16.0, 16.0),
                    source: VectorSource::svg(svg),
                    opacity: 1.0,
                },
                DisplayItem::SvgMask {
                    bounds: rect(2.0, 24.0, 16.0, 16.0),
                    source: svg.into(),
                    tint: Some(Hsla {
                        h: 1.0 / 3.0,
                        s: 1.0,
                        l: 0.5,
                        a: 1.0,
                    }),
                    opacity: 1.0,
                },
                DisplayItem::VectorPath {
                    transformed_window_logical_bounds: rect(40.0, 4.0, 16.0, 16.0),
                    path: Arc::new(path.clone()),
                },
                DisplayItem::TriangleMesh {
                    bounds: rect(24.0, 24.0, 24.0, 20.0),
                    corners: CornerRadii::uniform(0.0),
                    mesh: mesh.clone(),
                    style: MeshStyle {
                        view: identity,
                        projection,
                        base_color: [0.5, 0.5, 0.5],
                        edge_color: [0.0, 0.0, 0.0, 0.0],
                    },
                },
            ],
        );
        let red_ok = |p: [u8; 4]| p[3] > 200 && p[0] > 200 && p[1] < 60 && p[2] < 60;
        let green_ok = |p: [u8; 4]| p[3] > 200 && p[1] > 150 && p[0] < 90 && p[2] < 90;
        assert!(
            red_ok(frame.pixel(10, 10)),
            "{}: vector {:?}",
            painter.label,
            frame.pixel(10, 10)
        );
        assert!(
            green_ok(frame.pixel(10, 32)),
            "{}: tinted svg {:?}",
            painter.label,
            frame.pixel(10, 32)
        );
        let blue = frame.pixel(48, 12);
        assert!(
            blue[3] > 200 && blue[2] > 200 && blue[0] < 60,
            "{}: path {blue:?}",
            painter.label
        );
        assert!(frame.pixel(40, 40)[3] > 200, "{}: mesh", painter.label);
    }
}

#[test]
fn encoded_overflow_matches_the_painted_corners_at_every_scale() {
    use aqua_ui::element::{Container, Scroll};
    use aqua_ui::style::Style;

    let fonts = SharedFonts::new();
    let runs = SharedRuns::new();
    for mut painter in support::painters(&fonts, &runs) {
        for size in [SIZE, Size::new(65.0, 47.0), Size::new(381.0, 263.0)] {
            for scale in [1.0, 1.25, 2.0] {
                for corners in [
                    CornerRadii::uniform(12.0),
                    CornerRadii {
                        top_left: 0.0,
                        top_right: 16.0,
                        bottom_right: 12.0,
                        bottom_left: 8.0,
                    },
                ] {
                    let mut app = UiApp::new(fonts.clone(), runs.clone());
                    app.tree_mut().set_encoded_paint(true);
                    app.set_viewport(size.w, size.h, scale);
                    app.mount(move |_| {
                        Container::column()
                            .width(size.w)
                            .height(size.h)
                            .style(Style::new().corners(corners).clip(true))
                            .child(
                                Scroll::new()
                                    .width(size.w)
                                    .height(size.h)
                                    .child(
                                        Container::new()
                                            .width(size.w)
                                            .height(2.0 * size.h)
                                            .style(Style::new().background(red()).flex_shrink(0.0))
                                            .build(),
                                    )
                                    .build(),
                            )
                            .build()
                    })
                    .unwrap();
                    app.build_frame().unwrap();
                    let clipped = painter.paint(app.scene(), size, scale);
                    let expected = painter.paint(
                        &scene_of(vec![quad(rect(0.0, 0.0, size.w, size.h), corners)]),
                        size,
                        scale,
                    );
                    for (index, (actual, reference)) in
                        clipped.pixels().zip(expected.pixels()).enumerate()
                    {
                        assert!(
                            actual[3].abs_diff(reference[3]) <= 2,
                            "{}: child at ({}, {}) has coverage {} vs {} for {corners:?} at {scale}x, {size:?}",
                            painter.label, index % clipped.width, index / clipped.width, actual[3], reference[3]
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn rounded_clips_cut_the_corners_of_what_they_contain() {
    for mut painter in painters() {
        let frame = paint(
            &mut painter,
            vec![
                DisplayItem::PushClip {
                    bounds: rect(8.0, 8.0, 40.0, 32.0),
                    radius: 12.0,
                },
                quad(rect(0.0, 0.0, 64.0, 48.0), CornerRadii::uniform(0.0)),
                DisplayItem::PopClip,
            ],
        );
        assert!(frame.pixel(9, 9)[3] < 60, "{}: corner cut", painter.label);
        assert!(frame.pixel(28, 24)[3] > 250, "{}: inside", painter.label);
        assert_eq!(frame.pixel(56, 24)[3], 0, "{}: outside", painter.label);
    }
}

fn text_app() -> (UiApp, SharedFonts, SharedRuns) {
    let fonts = SharedFonts::new();
    let runs = SharedRuns::new();
    let mut app = UiApp::new(fonts.clone(), runs.clone());
    app.mount(|_| Text::new("Recover me").build()).unwrap();
    app.set_viewport(160.0, 64.0, 1.0);
    app.build_frame().unwrap();
    (app, fonts, runs)
}

fn lowered(lowering: &mut Lowering, scene: &Scene) -> Lowered {
    aqua_transport::Lowering::lower(lowering, scene, &context())
}

fn context() -> LowerContext {
    LowerContext {
        size: Size { w: 160.0, h: 64.0 },
        scale: 1.0,
        now: aqua_protocol::Instant::ZERO,
    }
}

fn rgba_path(path: VectorPath) -> DisplayItem {
    let raster = aqua::render::vector::VectorCache::default()
        .path(&path, Transform2D::IDENTITY)
        .unwrap();
    DisplayItem::Vector {
        bounds: raster.placement,
        source: raster.source,
        opacity: 1.0,
    }
}

#[test]
fn solid_path_masks_preserve_translucent_fill_and_stroke_edges() {
    let color = Hsla {
        h: 0.13,
        s: 0.71,
        l: 0.36,
        a: 0.43,
    };
    let gradient = BackgroundPaint::LinearGradient {
        angle: 37.0,
        color_space: aqua_core::GradientColorSpace::Srgb,
        stops: [
            aqua_core::BackgroundStop {
                percentage: 0.0,
                color,
            },
            aqua_core::BackgroundStop {
                percentage: 1.0,
                color,
            },
        ],
    };
    for style in [
        PathPaint::Fill {
            rule: FillRule::EvenOdd,
        },
        PathPaint::Stroke {
            width: 2.4,
            cap: aqua_core::vector::LineCap::Round,
            join: aqua_core::vector::LineJoin::Round,
            dash: vec![3.0, 1.0],
            dash_offset: 0.7,
        },
    ] {
        let path = VectorPath {
            commands_local: vec![
                PathCommand::Move(Point::new(0.0, 0.0)),
                PathCommand::Line(Point::new(22.0, 3.0)),
                PathCommand::Line(Point::new(6.0, 23.0)),
                PathCommand::Close,
            ],
            origin_window_logical: Point::new(11.3, 8.7),
            element_transform: Transform2D::IDENTITY,
            style,
            background: BackgroundPaint::Solid(color),
        };
        for mut painter in painters() {
            let item = |path| DisplayItem::VectorPath {
                transformed_window_logical_bounds: rect(8.0, 5.0, 32.0, 32.0),
                path: Arc::new(path),
            };
            let mask = paint(&mut painter, vec![item(path.clone())]);
            let mut colored = path.clone();
            colored.background = gradient;
            let rgba = paint(&mut painter, vec![rgba_path(colored)]);
            let error = mask
                .pixels()
                .zip(rgba.pixels())
                .flat_map(|(a, b)| a.into_iter().zip(b).map(|(a, b)| a.abs_diff(b)))
                .max()
                .unwrap();
            assert!(error <= 2, "{} {error}", painter.label);
            assert!(mask.pixels().any(|pixel| pixel[3] > 100));
            assert!(mask.pixels().all(|pixel| pixel[3] < 113));
        }
    }
}

#[test]
fn alpha_gradient_path_masks_match_rgba_fills_and_dashed_strokes() {
    for color in [
        Hsla {
            h: 0.0,
            s: 0.0,
            l: 1.0,
            a: 0.43,
        },
        Hsla {
            h: 0.13,
            s: 0.71,
            l: 0.36,
            a: 0.83,
        },
    ] {
        for style in [
            PathPaint::Fill {
                rule: FillRule::EvenOdd,
            },
            PathPaint::Stroke {
                width: 2.4,
                cap: aqua_core::vector::LineCap::Round,
                join: aqua_core::vector::LineJoin::Round,
                dash: vec![3.0, 1.0],
                dash_offset: 0.7,
            },
        ] {
            let path = VectorPath {
                commands_local: vec![
                    PathCommand::Move(Point::new(0.0, 0.0)),
                    PathCommand::Line(Point::new(22.0, 3.0)),
                    PathCommand::Line(Point::new(6.0, 23.0)),
                    PathCommand::Close,
                ],
                origin_window_logical: Point::new(11.3, 8.7),
                element_transform: Transform2D::IDENTITY,
                style,
                background: BackgroundPaint::LinearGradient {
                    angle: 37.0,
                    color_space: aqua_core::GradientColorSpace::Srgb,
                    stops: [
                        aqua_core::BackgroundStop {
                            percentage: 0.15,
                            color,
                        },
                        aqua_core::BackgroundStop {
                            percentage: 0.75,
                            color: Hsla { a: 0.0, ..color },
                        },
                    ],
                },
            };
            for mut painter in painters() {
                let mask = paint(
                    &mut painter,
                    vec![DisplayItem::VectorPath {
                        transformed_window_logical_bounds: rect(8.0, 5.0, 32.0, 32.0),
                        path: Arc::new(path.clone()),
                    }],
                );
                let rgba = paint(&mut painter, vec![rgba_path(path.clone())]);
                let error = mask
                    .pixels()
                    .zip(rgba.pixels())
                    .flat_map(|(a, b)| a.into_iter().zip(b).map(|(a, b)| a.abs_diff(b)))
                    .max()
                    .unwrap();
                eprintln!(
                    "{} alpha_gradient={color:?} maximum_channel_error={error}",
                    painter.label
                );
                assert!(error <= 2, "{} {color:?} {error}", painter.label);
                assert!(mask.pixels().any(|pixel| pixel[3] > 10));
                assert!(mask.pixels().any(|pixel| pixel[3] == 0));
            }
        }
    }
}

#[test]
fn constant_color_paths_reuse_curve_geometry_without_raster_uploads() {
    let color = Hsla {
        h: 0.2,
        s: 0.6,
        l: 0.4,
        a: 0.7,
    };
    for background in [
        BackgroundPaint::Solid(color),
        BackgroundPaint::LinearGradient {
            angle: 145.0,
            color_space: aqua_core::GradientColorSpace::Srgb,
            stops: [
                aqua_core::BackgroundStop {
                    percentage: 0.15,
                    color,
                },
                aqua_core::BackgroundStop {
                    percentage: 0.8,
                    color: Hsla { a: 0.0, ..color },
                },
            ],
        },
    ] {
        let path = VectorPath {
            commands_local: vec![
                PathCommand::Move(Point::new(0.0, 0.0)),
                PathCommand::Line(Point::new(1000.0, 0.0)),
                PathCommand::Line(Point::new(1000.0, 250.0)),
                PathCommand::Line(Point::new(0.0, 250.0)),
                PathCommand::Close,
            ],
            origin_window_logical: Point::new(0.0, 0.0),
            element_transform: Transform2D::IDENTITY,
            style: PathPaint::Fill {
                rule: FillRule::NonZero,
            },
            background,
        };
        let scene = |path| {
            scene_of(vec![DisplayItem::VectorPath {
                transformed_window_logical_bounds: rect(0.0, 0.0, 1000.0, 250.0),
                path: Arc::new(path),
            }])
        };
        let mut mask_lowering = Lowering::new(SharedFonts::new(), SharedRuns::new());
        let mask_scene = scene(path.clone());
        let mask = lowered(&mut mask_lowering, &mask_scene);
        assert!(mask
            .commands
            .iter()
            .any(|command| matches!(command, aqua_graph::PaintCommand::Slug(_))));
        let repeated = lowered(&mut mask_lowering, &mask_scene);
        assert_eq!(repeated.commands, mask.commands);
        assert!(repeated.uploads.textures.is_empty());
        assert_eq!(mask_lowering.residency().stats().rasterizations, 0);
        let mut colored = path;
        colored.background = BackgroundPaint::LinearGradient {
            angle: 0.0,
            color_space: aqua_core::GradientColorSpace::Srgb,
            stops: [
                aqua_core::BackgroundStop {
                    percentage: 0.0,
                    color,
                },
                aqua_core::BackgroundStop {
                    percentage: 1.0,
                    color: Hsla { l: 0.8, ..color },
                },
            ],
        };
        let mut color_lowering = Lowering::new(SharedFonts::new(), SharedRuns::new());
        let color_scene = scene(colored);
        let color_frame = lowered(&mut color_lowering, &color_scene);
        assert!(color_frame
            .commands
            .iter()
            .any(|command| matches!(command, aqua_graph::PaintCommand::Slug(_))));
        assert_eq!(color_lowering.residency().stats().rasterizations, 0);
        lowered(&mut mask_lowering, &color_scene);
        assert_eq!(mask_lowering.residency().stats().masks.entries, 0);
        assert_eq!(mask_lowering.residency().stats().colors.entries, 0);
    }
}

#[test]
fn atlas_uploads_are_sent_once_and_again_after_a_device_that_lost_its_textures() {
    let (app, fonts, runs) = text_app();
    let scene = app.scene();
    let mut lowering = Lowering::new(fonts, runs);
    let first = lowered(&mut lowering, scene);
    assert!(first.glyphs > 0 && !first.uploads.textures.is_empty());
    let steady = lowered(&mut lowering, scene);
    assert!(steady.uploads.textures.is_empty());
    aqua_transport::Lowering::device_recovered(&mut lowering);
    let rebuilt = lowered(&mut lowering, scene);
    assert!(!rebuilt.uploads.textures.is_empty());
    assert_eq!(rebuilt.glyphs, first.glyphs);
}

#[test]
fn a_device_that_replayed_its_textures_keeps_the_atlas() {
    let (app, fonts, runs) = text_app();
    let scene = app.scene();
    let signal = aqua::render::lower::RecoverySignal::default();
    let _listener = signal.listener();
    let mut lowering = Lowering::new(fonts, runs).with_recovery(signal);
    lowered(&mut lowering, scene);
    aqua_transport::Lowering::device_recovered(&mut lowering);
    assert!(lowered(&mut lowering, scene).uploads.textures.is_empty());
}

#[test]
fn a_device_that_needs_reuploads_clears_the_atlas_through_the_listener() {
    let (app, fonts, runs) = text_app();
    let scene = app.scene();
    let signal = aqua::render::lower::RecoverySignal::default();
    let listener = signal.listener();
    let mut lowering = Lowering::new(fonts, runs).with_recovery(signal);
    lowered(&mut lowering, scene);
    listener.textures_lost();
    aqua_transport::Lowering::device_recovered(&mut lowering);
    assert!(!lowered(&mut lowering, scene).uploads.textures.is_empty());
}

#[test]
fn trimming_everything_releases_pages_that_the_last_frame_did_not_use() {
    let (app, fonts, runs) = text_app();
    let scene = app.scene();
    let mut lowering = Lowering::new(fonts, runs);
    lowered(&mut lowering, scene);
    let empty = Scene::new();
    lowered(&mut lowering, &empty);
    let freed =
        aqua_transport::Lowering::trim(&mut lowering, aqua_transport::TrimRequest::Everything);
    assert!(freed > 0);
    let after = lowered(&mut lowering, &empty);
    assert!(after
        .uploads
        .textures
        .iter()
        .any(|upload| matches!(upload.op, aqua_protocol::TextureOp::Release)));
}

fn resident_images(lowering: &Lowering) -> Vec<aqua_media::atlas::ImageKey> {
    lowering
        .residency()
        .page_keys()
        .1
        .into_iter()
        .flatten()
        .filter_map(|key| match key {
            aqua_media::residency::ColorKey::Image(key) => Some(key),
            _ => None,
        })
        .collect()
}

fn image_item(bounds: Rect) -> DisplayItem {
    DisplayItem::Image {
        bounds,
        layer: 7,
        fit: aqua_core::image::ImageFit::Fill,
        position: Point { x: 0.5, y: 0.5 },
        source: rect(0.0, 0.0, 1.0, 1.0),
        opacity: 1.0,
        rounded_clip: 0.0,
    }
}

#[test]
fn monochrome_uploads_match_rgba_across_reduction_recovery_and_replacement() {
    use aqua::images::MonochromeImage;
    use aqua::render::link::ExternalUpdate;

    let ink = [249, 33, 101, 37];
    let pattern = |x: u32, y: u32| (x + 3 * y) % 5 < 2;
    let rgba: Vec<_> = (0..37)
        .flat_map(|y| (0..65).map(move |x| if pattern(x, y) { ink } else { [0; 4] }))
        .flatten()
        .collect();
    let mask = Arc::new(MonochromeImage::from_fn(65, 37, ink, pattern).unwrap());
    let retained = Arc::downgrade(&mask);
    let mut packed = Lowering::new(SharedFonts::new(), SharedRuns::new());
    let mut plain = Lowering::new(SharedFonts::new(), SharedRuns::new());
    packed.apply_external(ExternalUpdate::Monochrome {
        layer: 7,
        image: mask,
    });
    plain.register_image(7, 65, 37, &rgba);

    for (width, height) in [(16.0, 9.0), (65.0, 37.0)] {
        let scene = scene_of(vec![image_item(rect(0.0, 0.0, width, height))]);
        for _ in 0..2 {
            let reference = lowered(&mut plain, &scene).uploads;
            assert!(reference.upload_bytes() > 0);
            assert_eq!(
                lowered(&mut packed, &scene).uploads.textures,
                reference.textures
            );
            assert!(lowered(&mut packed, &scene).uploads.textures.is_empty());
            aqua_transport::Lowering::device_recovered(&mut plain);
            aqua_transport::Lowering::device_recovered(&mut packed);
        }
    }
    packed.register_image(7, 1, 1, &[255; 4]);
    assert!(retained.upgrade().is_none());
    assert!(resident_images(&packed).is_empty());
}

#[test]
fn images_drawn_small_upload_a_reduced_copy_and_release_every_level() {
    let mut lowering = Lowering::new(SharedFonts::new(), SharedRuns::new());
    lowering.register_image(7, 128, 128, &vec![200; 128 * 128 * 4]);
    lowered(
        &mut lowering,
        &scene_of(vec![image_item(rect(0.0, 0.0, 16.0, 16.0))]),
    );
    let small = resident_images(&lowering);
    assert_eq!(small.len(), 1);
    assert_eq!(
        (small[0].frame, small[0].width, small[0].height),
        (3, 16, 16)
    );
    lowered(
        &mut lowering,
        &scene_of(vec![image_item(rect(0.0, 0.0, 128.0, 128.0))]),
    );
    let both = resident_images(&lowering);
    assert!(both.iter().any(|key| key.frame == 0 && key.width == 128));
    assert!(both.iter().any(|key| key.frame == 3));
    lowering.release_image(7);
    lowered(&mut lowering, &Scene::new());
    assert!(resident_images(&lowering).is_empty());
}

#[test]
fn culling_while_walking_matches_culling_the_finished_commands() {
    let region = rect(100.0, 20.0, 40.0, 30.0);
    let scene = scene_of(vec![
        quad(rect(2.0, 2.0, 20.0, 20.0), CornerRadii::uniform(0.0)),
        DisplayItem::PushClip {
            bounds: rect(0.0, 0.0, 60.0, 40.0),
            radius: 0.0,
        },
        quad(rect(30.0, 10.0, 20.0, 20.0), CornerRadii::uniform(4.0)),
        DisplayItem::PopClip,
        DisplayItem::Rect {
            bounds: rect(110.0, 25.0, 10.0, 10.0),
            radius: 2.0,
            fill: red(),
            border_width: 1.0,
            border_color: red(),
            shadow: Some((2.0, 2.0, 6.0, red())),
        },
        DisplayItem::Rect {
            bounds: rect(300.0, 25.0, 10.0, 10.0),
            radius: 2.0,
            fill: red(),
            border_width: 0.0,
            border_color: Oklch::TRANSPARENT,
            shadow: Some((2.0, 2.0, 6.0, red())),
        },
        DisplayItem::PushOpacity(0.5),
        quad(rect(200.0, 30.0, 8.0, 8.0), CornerRadii::uniform(0.0)),
        DisplayItem::PopOpacity,
    ]);
    let walk = |early: bool| {
        let mut lowering = Lowering::new(SharedFonts::new(), SharedRuns::new());
        lowering.set_cull(early.then_some(region));
        lowering
            .commands(&scene, SIZE, 1.0, aqua_protocol::Instant::ZERO)
            .0
    };
    let early = walk(true);
    let mut late = walk(false);
    aqua::render::cull::cull(&mut late, &[region]);
    assert_eq!(early, late);
    assert!(!early.is_empty());
    assert!(early.len() < walk(false).len());
}

#[test]
fn leaves_outside_the_active_clip_are_not_lowered() {
    let count = |offset: f32| {
        let scene = scene_of(vec![
            DisplayItem::PushClip {
                bounds: rect(0.0, 0.0, 64.0, 48.0),
                radius: 0.0,
            },
            DisplayItem::PushTransform(Transform2D::translate(0.0, offset)),
            quad(rect(4.0, 4.0, 10.0, 10.0), CornerRadii::uniform(0.0)),
            quad(rect(4.0, 200.0, 10.0, 10.0), CornerRadii::uniform(0.0)),
            DisplayItem::PopTransform,
            DisplayItem::PopClip,
        ]);
        let mut lowering = Lowering::new(SharedFonts::new(), SharedRuns::new());
        lowering
            .commands(&scene, SIZE, 1.0, aqua_protocol::Instant::ZERO)
            .0
            .len()
    };
    let unshifted = count(0.0);
    let shifted = count(-196.0);
    let hidden = count(-400.0);
    assert_eq!(unshifted, shifted);
    assert!(hidden < unshifted);
}

#[test]
fn scrolling_a_long_paragraph_only_resolves_nearby_glyphs_and_reveals_the_same_ink() {
    use aqua_graph::PaintCommand;
    let fonts = SharedFonts::new();
    let runs = SharedRuns::new();
    let mut app = UiApp::new(fonts.clone(), runs.clone());
    let message = (0..240)
        .map(|index| format!("Ålesund {index:04} • arrivée\n"))
        .collect::<String>();
    app.mount(move |_| {
        Text::new(message.clone())
            .font_size(16.0)
            .wrap(true)
            .build()
    })
    .unwrap();
    app.set_viewport(360.0, 9000.0, 1.0);
    app.build_frame().unwrap();
    let text = app
        .scene()
        .ordered()
        .find_map(|(_, item)| matches!(item, DisplayItem::Text { .. }).then(|| item.clone()))
        .unwrap();
    let visible = |commands: &[PaintCommand], clip: Rect, offset: f32| {
        let mut bounds = Vec::new();
        for command in commands {
            if let PaintCommand::Glyphs(run) = command {
                bounds.extend(
                    run.glyphs
                        .iter()
                        .map(|glyph| glyph.bounds.translate(0.0, offset))
                        .filter(|rect| !rect.intersect(clip).is_empty()),
                );
            }
        }
        bounds.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
        bounds
    };
    let mut lowering = Lowering::new(fonts, runs);
    let view = Size::new(360.0, 9000.0);
    let (complete, _, all) = lowering.commands(
        &scene_of(vec![text.clone()]),
        view,
        1.0,
        aqua_protocol::Instant::ZERO,
    );
    let mut lowering_clipped = |scroll: f32, clip: Rect| {
        let scene = scene_of(vec![
            DisplayItem::PushClip {
                bounds: clip,
                radius: 0.0,
            },
            DisplayItem::PushTransform(Transform2D::translate(0.0, -scroll)),
            text.clone(),
            DisplayItem::PopTransform,
            DisplayItem::PopClip,
        ]);
        let (partial, _, report) = lowering.commands(
            &scene,
            Size::new(360.0, 180.0),
            1.0,
            aqua_protocol::Instant::ZERO,
        );
        let expected = visible(&complete, clip, -scroll);
        assert!(!expected.is_empty());
        assert_eq!(visible(&partial, clip, 0.0), expected);
        assert!(
            report.glyphs * 4 < all.glyphs,
            "{} of {} glyphs were resolved at {scroll}",
            report.glyphs,
            all.glyphs
        );
    };
    for (scroll, clip) in [
        (0.0, rect(0.0, 0.0, 330.0, 64.0)),
        (1400.0, rect(10.0, 65.0, 305.0, 82.0)),
        (2514.0, rect(0.0, 15.0, 300.0, 126.0)),
        (0.0, rect(0.0, 0.0, 330.0, 155.0)),
    ] {
        lowering_clipped(scroll, clip);
    }
    let (restored, _, _) = lowering.commands(
        &scene_of(vec![text]),
        view,
        1.0,
        aqua_protocol::Instant::ZERO,
    );
    assert_eq!(restored, complete);
}

#[test]
fn stable_outline_text_reuses_commands_and_moving_text_keeps_its_position() {
    let fonts = SharedFonts::new();
    let runs = SharedRuns::new();
    let mut app = UiApp::new(fonts.clone(), runs.clone());
    app.mount(|_| Text::new("Re").font_size(160.0).build())
        .unwrap();
    app.set_viewport(160.0, 64.0, 1.0);
    app.build_frame().unwrap();
    let mut lowering = Lowering::new(fonts.clone(), runs.clone());
    let view = Size::new(160.0, 64.0);
    let mut covered = Scene::new();
    covered.insert(DisplayItem::PushTextOpacity(Arc::from([
        aqua_core::scene::TextOpacityRange {
            bytes: 0..100,
            opacity: 1.0,
        },
    ])));
    for (_, item) in app.scene().ordered() {
        covered.insert(item.clone());
    }
    covered.insert(DisplayItem::PopTextOpacity);
    let (first, _, cold) = lowering.commands(&covered, view, 1.0, aqua_protocol::Instant::ZERO);
    let (reused, _, warm) = lowering.commands(&covered, view, 1.0, aqua_protocol::Instant::ZERO);
    assert!(warm.cached_text_runs > 0);
    assert_eq!(first, reused);
    assert_eq!(warm.glyphs, cold.glyphs);
    assert_eq!(warm.curves, cold.curves);
    let shifted = scene_of(
        app.scene()
            .ordered()
            .map(|(_, item)| {
                let mut item = item.clone();
                if let DisplayItem::Text { at: origin, .. } = &mut item {
                    origin[0] += 12.0;
                    origin[1] += 4.0;
                }
                item
            })
            .collect(),
    );
    let (moved, _, _) = lowering.commands(&shifted, view, 1.0, aqua_protocol::Instant::ZERO);
    let mut fresh = Lowering::new(fonts, runs);
    let (expected, _, _) = fresh.commands(&shifted, view, 1.0, aqua_protocol::Instant::ZERO);
    assert_eq!(moved, expected);
    assert_ne!(moved, reused);
}

#[test]
fn sharp_inset_borders_follow_all_rounded_corners() {
    for mut painter in painters() {
        for corners in [
            CornerRadii::uniform(10.0),
            CornerRadii {
                top_left: 10.0,
                top_right: 6.0,
                bottom_right: 12.0,
                bottom_left: 4.0,
            },
        ] {
            let bounds = rect(8.0, 8.0, 48.0, 32.0);
            let inset = paint(
                &mut painter,
                vec![DisplayItem::Shadow {
                    bounds,
                    corners,
                    layer: ShadowLayer {
                        dx: 0.0,
                        dy: 0.0,
                        blur: 0.0,
                        spread: 1.0,
                        inset: true,
                        color: red(),
                    },
                }],
            );
            let border = paint(
                &mut painter,
                vec![DisplayItem::Quad {
                    bounds,
                    corners,
                    fill: Oklch::TRANSPARENT,
                    border_widths: Insets::uniform(1.0),
                    border_color: red(),
                    dashed: false,
                }],
            );
            for y in 0..48 {
                for x in 0..64 {
                    assert_eq!(
                        inset.pixel(x, y),
                        border.pixel(x, y),
                        "{}: corner mismatch at ({x}, {y})",
                        painter.label
                    );
                }
            }
        }
    }
}

const SWEPT: Size = Size { w: 200.0, h: 80.0 };

fn sweep_over(bounds: Rect) -> DisplayItem {
    DisplayItem::PushHslTextShimmer(
        aqua_core::scene::TextShimmer {
            key: 11,
            spread: 40.0,
            target: aqua_core::HslTextColor {
                hue_degrees: 0.0,
                saturation: 0.0,
                lightness: 0.0,
                alpha: 1.0,
            },
            duration: std::time::Duration::from_secs(2),
            delay: std::time::Duration::ZERO,
        }
        .over(bounds),
    )
}

fn swept_label(fonts: &SharedFonts, runs: &SharedRuns) -> impl Fn(f32) -> DisplayItem {
    let mut layout = aqua_text::TextLayout::new();
    layout.set_text(
        "MMMMMMMMMMMMMMMM",
        &aqua_text::TextStyle {
            size_px: 16.0,
            line_height_px: 24.0,
            ..aqua_text::TextStyle::default()
        },
    );
    layout.set_scale(1.0);
    layout.layout(&mut fonts.lock());
    let (id, revision) = runs.lock().insert(layout);
    move |x| DisplayItem::Text {
        gradient: None,
        at: [x, 0.0],
        run: aqua_core::scene::TextRun { id: id.0, revision },
        color: Oklch::WHITE,
        opacity: 1.0,
    }
}

fn assert_sweeps_alike(
    fonts: &SharedFonts,
    runs: &SharedRuns,
    expected: Vec<DisplayItem>,
    actual: Vec<DisplayItem>,
) {
    let at = |ms: u64| aqua::Instant::from_nanos(ms * 1_000_000);
    let unswept = scene_of(
        expected
            .iter()
            .filter(|item| {
                !matches!(
                    item,
                    DisplayItem::PushHslTextShimmer(_) | DisplayItem::PopHslTextColorMap
                )
            })
            .cloned()
            .collect(),
    );
    let (expected, actual) = (scene_of(expected), scene_of(actual));
    for ((mut still, mut moved), mut plain) in support::painters(fonts, runs)
        .into_iter()
        .zip(support::painters(fonts, runs))
        .zip(support::painters(fonts, runs))
    {
        still.paint_at(&expected, SWEPT, 1.0, at(0));
        moved.paint_at(&actual, SWEPT, 1.0, at(0));
        let wanted = still.paint_at(&expected, SWEPT, 1.0, at(700));
        let painted = moved.paint_at(&actual, SWEPT, 1.0, at(700));
        assert!(
            wanted.pixels().any(|pixel| pixel[3] > 80),
            "{}: the label paints",
            still.label
        );
        assert_ne!(
            wanted.rgba8,
            plain.paint_at(&unswept, SWEPT, 1.0, at(700)).rgba8,
            "{}: the sweep recolours the label",
            still.label
        );
        assert_eq!(
            wanted.rgba8, painted.rgba8,
            "{}: the sweep sits where it was pushed",
            still.label
        );
    }
}

#[test]
fn a_shimmer_sweeps_in_the_space_it_was_pushed_in_whatever_its_text_draws_under() {
    let fonts = SharedFonts::new();
    let runs = SharedRuns::new();
    let text = swept_label(&fonts, &runs);
    assert_sweeps_alike(
        &fonts,
        &runs,
        vec![
            sweep_over(rect(20.0, 0.0, 120.0, 40.0)),
            text(20.0),
            DisplayItem::PopHslTextColorMap,
        ],
        vec![
            DisplayItem::PushTransform(Transform2D::translate(-80.0, 0.0)),
            sweep_over(rect(100.0, 0.0, 120.0, 40.0)),
            DisplayItem::PushTransform(Transform2D::translate(80.0, 0.0)),
            text(20.0),
            DisplayItem::PopTransform,
            DisplayItem::PopHslTextColorMap,
            DisplayItem::PopTransform,
        ],
    );
}

#[test]
fn a_shimmer_pushed_under_a_rotation_sweeps_the_rotated_box() {
    let fonts = SharedFonts::new();
    let runs = SharedRuns::new();
    let text = swept_label(&fonts, &runs);
    let (sin, cos) = 0.05_f32.sin_cos();
    let tilt = Transform2D {
        a: cos,
        b: sin,
        c: -sin,
        d: cos,
        tx: 40.0,
        ty: 10.0,
    };
    let label = rect(0.0, 0.0, 120.0, 40.0);
    let corners = [
        Point::new(label.x, label.y),
        Point::new(label.right(), label.y),
        Point::new(label.x, label.bottom()),
        Point::new(label.right(), label.bottom()),
    ]
    .map(|corner| tilt.apply(corner));
    let on_screen = Rect::from_edges(
        corners.iter().map(|p| p.x).fold(f32::INFINITY, f32::min),
        corners.iter().map(|p| p.y).fold(f32::INFINITY, f32::min),
        corners
            .iter()
            .map(|p| p.x)
            .fold(f32::NEG_INFINITY, f32::max),
        corners
            .iter()
            .map(|p| p.y)
            .fold(f32::NEG_INFINITY, f32::max),
    );
    assert_sweeps_alike(
        &fonts,
        &runs,
        vec![
            sweep_over(on_screen),
            DisplayItem::PushTransform(tilt),
            text(0.0),
            DisplayItem::PopTransform,
            DisplayItem::PopHslTextColorMap,
        ],
        vec![
            DisplayItem::PushTransform(tilt),
            sweep_over(label),
            text(0.0),
            DisplayItem::PopHslTextColorMap,
            DisplayItem::PopTransform,
        ],
    );
}

#[test]
fn inline_gradients_restart_on_each_line_and_yield_to_selection() {
    use aqua_core::scene::{HslaTextSelection, TextGradient};
    use aqua_graph::PaintCommand;
    use aqua_text::{StyledSpan, TextStyle};

    for size_px in [16.0, 160.0] {
        let fonts = SharedFonts::new();
        let runs = SharedRuns::new();
        let mut app = UiApp::new(fonts.clone(), runs.clone());
        let gradient = TextGradient::Linear {
            start: [0.5, 0.0],
            end: [0.5, 1.0],
            colors: [red(), Oklch::BLACK],
        };
        app.mount(move |_| {
            let style = TextStyle {
                size_px,
                line_height_px: size_px * 1.4,
                ..TextStyle::default()
            };
            Text::new("")
                .spans(vec![
                    StyledSpan::new("A", style.clone()),
                    StyledSpan::new("BC\nD", style.clone()).text_gradient(gradient),
                    StyledSpan::new("E", style),
                ])
                .wrap(true)
                .build()
        })
        .unwrap();
        let view = Size::new(900.0, 700.0);
        app.set_viewport(view.w, view.h, 1.0);
        app.build_frame().unwrap();
        let mut scene = Scene::new();
        scene.insert(DisplayItem::PushHslaTextSelection(HslaTextSelection {
            bytes: 2..3,
            ink: Hsla {
                h: 0.0,
                s: 0.0,
                l: 1.0,
                a: 1.0,
            },
        }));
        for (_, item) in app.scene().ordered() {
            scene.insert(item.clone());
        }
        scene.insert(DisplayItem::PopHslaTextSelection);
        let mut lowering = Lowering::new(fonts, runs);
        let (commands, _, _) = lowering.commands(&scene, view, 1.0, aqua_protocol::Instant::ZERO);
        let inks: Vec<_> = commands
            .iter()
            .flat_map(|command| {
                let (ink, count) = match command {
                    PaintCommand::Glyphs(run) => (run.ink, run.glyphs.len()),
                    PaintCommand::Slug(run) => (run.ink, run.glyphs.len()),
                    _ => (None, 0),
                };
                std::iter::repeat_n(ink, count)
            })
            .collect();
        assert_eq!(
            inks.iter().map(Option::is_some).collect::<Vec<_>>(),
            [false, true, false, true, false]
        );
        assert_ne!(inks[1], inks[3]);
    }
}

#[test]
fn retained_uploads_share_opaque_pixels_and_recover_translucent_masks() {
    use aqua::render::link::ExternalUpdate;

    let mut lowering = Lowering::new(SharedFonts::new(), SharedRuns::new());
    let scene = scene_of(vec![image_item(rect(0.0, 0.0, 2.0, 1.0))]);
    let original: Arc<[u8]> = Arc::from([255, 0, 0, 255, 0, 255, 0, 255]);
    let retained = Arc::downgrade(&original);
    let upload = |lowering: &mut Lowering, expected: &[u8]| {
        let batch = lowered(lowering, &scene).uploads;
        assert!(batch.textures.iter().any(|texture| {
            matches!(&texture.op, aqua_protocol::TextureOp::Write { data, .. }
                if data.windows(expected.len()).any(|pixels| pixels == expected))
        }));
    };
    lowering.apply_external(ExternalUpdate::whole_image(7, 2, 1, original));
    assert!(retained.upgrade().is_some());
    upload(&mut lowering, &[255, 0, 0, 255, 0, 255, 0, 255]);
    let mask: Arc<[u8]> = Arc::from([90, 50, 20, 0, 240, 80, 10, 128]);
    let released = Arc::downgrade(&mask);
    lowering.apply_external(ExternalUpdate::whole_image(7, 2, 1, mask));
    assert!(retained.upgrade().is_none());
    assert!(released.upgrade().is_none());
    upload(&mut lowering, &[0, 0, 0, 0, 120, 40, 5, 128]);
    aqua_transport::Lowering::device_recovered(&mut lowering);
    upload(&mut lowering, &[0, 0, 0, 0, 120, 40, 5, 128]);
}

#[test]
fn a_changed_part_of_an_image_replaces_only_its_own_pixels() {
    use aqua::render::link::ExternalUpdate;

    let part = |y: u32, rgba: [u8; 4]| ExternalUpdate::Image {
        layer: 7,
        width: 2,
        height: 2,
        region: aqua_protocol::TextureRegion {
            x: 1,
            y,
            extent: aqua_graph::Extent::new(1, 1),
        },
        rgba: Arc::from(rgba),
    };
    let scene = scene_of(vec![image_item(rect(0.0, 0.0, 2.0, 2.0))]);
    let red = [255, 0, 0, 255];
    let whole = |pixels: [[u8; 4]; 4]| {
        ExternalUpdate::whole_image(7, 2, 2, Arc::from(pixels.as_flattened()))
    };
    let uploaded = |updates: Vec<ExternalUpdate>| {
        let mut lowering = Lowering::new(SharedFonts::new(), SharedRuns::new());
        for update in updates {
            lowering.apply_external(update);
            lowered(&mut lowering, &scene);
        }
        aqua_transport::Lowering::device_recovered(&mut lowering);
        lowered(&mut lowering, &scene).uploads
    };
    assert_eq!(
        uploaded(vec![
            whole([red; 4]),
            part(0, [0, 255, 0, 255]),
            part(1, [240, 80, 10, 128]),
        ]),
        uploaded(vec![whole([
            red,
            [0, 255, 0, 255],
            red,
            [240, 80, 10, 128],
        ])]),
    );
}

fn painted(frame: &Frame) -> usize {
    frame
        .pixels()
        .filter(|pixel| pixel[0] > 128 && pixel[1] < 64)
        .count()
}

#[test]
fn content_under_a_collapsed_or_broken_transform_paints_nothing() {
    for transform in [
        Transform2D::scale(0.0, 0.0),
        Transform2D::scale(1.0, 0.0),
        Transform2D::translate(f32::NAN, 0.0),
    ] {
        for mut painter in painters() {
            let frame = paint(
                &mut painter,
                vec![
                    DisplayItem::PushTransform(transform),
                    quad(rect(8.0, 8.0, 30.0, 20.0), CornerRadii::default()),
                    DisplayItem::PushTransform(Transform2D::translate(2.0, 2.0)),
                    quad(rect(30.0, 20.0, 20.0, 20.0), CornerRadii::default()),
                    DisplayItem::PopTransform,
                    DisplayItem::PopTransform,
                ],
            );
            assert_eq!(painted(&frame), 0, "{}: {transform:?}", painter.label);
            let after = paint(
                &mut painter,
                vec![
                    DisplayItem::PushTransform(transform),
                    quad(rect(8.0, 8.0, 30.0, 20.0), CornerRadii::default()),
                    DisplayItem::PopTransform,
                    quad(rect(40.0, 30.0, 10.0, 10.0), CornerRadii::default()),
                ],
            );
            assert_eq!(painted(&after), 100, "{}: {transform:?}", painter.label);
        }
    }
}

fn checkers() -> Vec<DisplayItem> {
    (0..8)
        .flat_map(|column| {
            (0..6).map(move |row| DisplayItem::Rect {
                bounds: rect(column as f32 * 8.0, row as f32 * 8.0, 8.0, 8.0),
                radius: 0.0,
                fill: match (column + row) % 2 {
                    0 => Oklch::from_srgb8(250, 250, 250, 1.0),
                    _ => Oklch::from_srgb8(0, 0, 0, 1.0),
                },
                border_width: 0.0,
                border_color: Oklch::TRANSPARENT,
                shadow: None,
            })
        })
        .collect()
}

#[test]
fn a_backdrop_blur_keeps_each_of_its_own_corner_radii() {
    let glass = rect(8.0, 8.0, 48.0, 32.0);
    for mut painter in painters() {
        let mut items = checkers();
        items.push(DisplayItem::BackdropBlurRounded {
            bounds: glass,
            radius: 6.0,
            corners: CornerRadii {
                top_left: 0.0,
                top_right: 14.0,
                bottom_right: 0.0,
                bottom_left: 14.0,
            },
        });
        let blurred = painter.paint(&scene_of(items), SIZE, 1.0);
        let sharp = painter.paint(&scene_of(checkers()), SIZE, 1.0);
        let changed = |x: usize, y: usize| blurred.pixel(x, y) != sharp.pixel(x, y);
        assert!(changed(9, 9), "{}: square corner left sharp", painter.label);
        assert!(
            changed(54, 38),
            "{}: square corner left sharp",
            painter.label
        );
        assert!(!changed(54, 9), "{}: rounded corner blurred", painter.label);
        assert!(!changed(9, 38), "{}: rounded corner blurred", painter.label);
        assert_eq!(painter.report.approximated, 0, "{}", painter.label);
    }
}

#[test]
fn a_rotated_shader_preserves_local_uvs_and_leaves_the_unused_corners_clear() {
    fn fragment(_: &[f32], uv: [f32; 2]) -> [f32; 4] {
        if uv[0] < 0.4 {
            [1.0, 0.0, 0.0, 1.0]
        } else {
            [0.0, 0.0, 1.0, 1.0]
        }
    }
    let mut painter = support::reference(SharedFonts::new(), SharedRuns::new());
    let shader = DisplayItem::Shader {
        bounds: rect(0.0, 0.0, 30.0, 12.0),
        program: Arc::new(aqua_core::shader::FragmentShader {
            name: "test.turned".into(),
            compiled: None,
            hlsl: "".into(),
            entry: "shade".into(),
            reference: Some(aqua_core::shader::ReferenceShader(fragment)),
        }),
        parameters: Arc::from([]),
        animated: false,
    };
    let transform = Transform2D {
        a: 0.8,
        b: 0.6,
        c: -0.6,
        d: 0.8,
        tx: 24.0,
        ty: 4.0,
    };
    let frame = paint(
        &mut painter,
        vec![
            DisplayItem::PushTransform(transform),
            shader,
            DisplayItem::PopTransform,
        ],
    );
    assert_eq!(frame.pixel(23, 11), [255, 0, 0, 255]);
    assert_eq!(frame.pixel(39, 23), [0, 0, 255, 255]);
    assert_eq!(frame.pixel(18, 6)[3], 0);
    assert_eq!(frame.pixel(46, 29)[3], 0);
    assert_eq!(painter.report.approximated, 0);
}

#[test]
fn a_quarter_turn_rotates_the_text_baseline_with_its_origin() {
    let (app, fonts, runs) = text_app();
    let mut painter = support::reference(fonts, runs);
    let size = Size::new(160.0, 160.0);
    let width_and_height = |frame: Frame| {
        let ink = frame
            .pixels()
            .enumerate()
            .filter(|(_, pixel)| pixel[3] > 100)
            .map(|(index, _)| {
                rect(
                    (index % frame.width) as f32,
                    (index / frame.width) as f32,
                    1.0,
                    1.0,
                )
            })
            .reduce(Rect::union)
            .expect("the text has visible ink");
        (ink.w, ink.h)
    };
    let (width, height) = width_and_height(painter.paint(app.scene(), size, 1.0));
    let mut turned = Scene::new();
    turned.insert(DisplayItem::PushTransform(Transform2D {
        a: 0.0,
        b: 1.0,
        c: -1.0,
        d: 0.0,
        tx: size.w,
        ty: 0.0,
    }));
    for (_, item) in app.scene().ordered() {
        turned.insert(item.clone());
    }
    turned.insert(DisplayItem::PopTransform);
    let (turned_width, turned_height) = width_and_height(painter.paint(&turned, size, 1.0));
    assert!(width > 3.0 * height && height > 0.0);
    assert!((width - turned_height).abs() <= 3.0);
    assert!((height - turned_width).abs() <= 3.0);
}

#[test]
fn a_turned_box_keeps_its_square_and_round_corners_in_local_order() {
    let corners = CornerRadii {
        top_left: 8.0,
        bottom_right: 8.0,
        ..CornerRadii::default()
    };
    let transform = Transform2D {
        a: 0.0,
        b: 1.0,
        c: -1.0,
        d: 0.0,
        tx: 44.0,
        ty: 8.0,
    };
    for mut painter in painters() {
        let frame = paint(
            &mut painter,
            vec![
                DisplayItem::PushTransform(transform),
                quad(rect(0.0, 0.0, 26.0, 18.0), corners),
                DisplayItem::PopTransform,
            ],
        );
        assert_eq!(frame.pixel(43, 8)[3], 0, "{}", painter.label);
        assert_eq!(frame.pixel(26, 33)[3], 0, "{}", painter.label);
        assert!(frame.pixel(26, 8)[3] > 250, "{}", painter.label);
        assert!(frame.pixel(43, 33)[3] > 250, "{}", painter.label);
        assert_eq!(painter.report.approximated, 0, "{}", painter.label);
    }
}

const ARROW: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 20 20\"><rect x=\"0\" y=\"0\" width=\"20\" height=\"20\" fill=\"#ffffff\"/></svg>";

fn turned_svg(radians: f32) -> DisplayItem {
    DisplayItem::TransformedSvg {
        bounds: rect(22.0, 14.0, 20.0, 20.0),
        source: Arc::from(ARROW),
        tint: Hsla {
            h: 0.0,
            s: 1.0,
            l: 0.5,
            a: 1.0,
        },
        opacity: 1.0,
        transform: aqua_core::scene::SvgTransform {
            scale: Point::new(1.0, 1.0),
            translation: Point::ZERO,
            rotation_radians: radians,
        },
    }
}

#[test]
fn a_rotated_svg_turns_smoothly_and_keeps_its_corners() {
    for mut painter in painters() {
        let square = paint(&mut painter, vec![turned_svg(0.0)]);
        let diamond = paint(&mut painter, vec![turned_svg(std::f32::consts::FRAC_PI_4)]);
        let nudged = paint(
            &mut painter,
            vec![turned_svg(std::f32::consts::FRAC_PI_4 + 0.01)],
        );
        let area = |frame: &Frame| painted(frame) as f32;
        assert!(
            (area(&diamond) - area(&square)).abs() < area(&square) * 0.12,
            "{}: {} vs {}",
            painter.label,
            area(&diamond),
            area(&square)
        );
        assert!(
            painted(&diamond) > 0 && diamond.pixel(32, 24)[0] > 128,
            "{}",
            painter.label
        );
        assert!(
            diamond.pixel(32, 11)[0] > 128,
            "{}: tip clipped",
            painter.label
        );
        assert_ne!(diamond.rgba8, nudged.rgba8, "{}", painter.label);
    }
}

#[test]
fn a_tinted_path_under_a_rotation_is_painted_turned() {
    let bar = VectorPath {
        commands_local: vec![
            PathCommand::Move(Point::new(0.0, 0.0)),
            PathCommand::Line(Point::new(40.0, 0.0)),
            PathCommand::Line(Point::new(40.0, 6.0)),
            PathCommand::Line(Point::new(0.0, 6.0)),
            PathCommand::Close,
        ],
        origin_window_logical: Point::new(12.0, 21.0),
        element_transform: Transform2D::IDENTITY,
        style: PathPaint::Fill {
            rule: FillRule::NonZero,
        },
        background: BackgroundPaint::Solid(Hsla {
            h: 0.0,
            s: 1.0,
            l: 0.5,
            a: 1.0,
        }),
    };
    for mut painter in painters() {
        let frame = paint(
            &mut painter,
            vec![
                DisplayItem::PushTransform(Transform2D::rotate_about(
                    Point::new(32.0, 24.0),
                    std::f32::consts::FRAC_PI_2,
                )),
                DisplayItem::VectorPath {
                    transformed_window_logical_bounds: rect(12.0, 21.0, 40.0, 6.0),
                    path: Arc::new(bar.clone()),
                },
                DisplayItem::PopTransform,
            ],
        );
        let red = |x: usize, y: usize| {
            let pixel = frame.pixel(x, y);
            pixel[0] > 128 && pixel[1] < 64
        };
        assert!(
            red(32, 8) && red(32, 40),
            "{}: the turned bar",
            painter.label
        );
        assert!(
            !red(16, 24) && !red(48, 24),
            "{}: the unturned bar",
            painter.label
        );
    }
}

#[test]
fn a_rotated_svg_reports_the_area_it_covers() {
    let item = turned_svg(std::f32::consts::FRAC_PI_4);
    let covered = item.bounds().expect("an svg has bounds");
    let half = 10.0 * std::f32::consts::SQRT_2;
    assert!((covered.w - 2.0 * half).abs() < 0.01, "{covered:?}");
    assert!((covered.x - (32.0 - half)).abs() < 0.01, "{covered:?}");
}

#[test]
fn a_path_clip_that_yields_no_outline_hides_its_content_and_says_so() {
    let mut lowering = Lowering::new(SharedFonts::new(), SharedRuns::new());
    let path = VectorPath {
        commands_local: Vec::new(),
        origin_window_logical: Point::ZERO,
        element_transform: Transform2D::IDENTITY,
        style: PathPaint::Fill {
            rule: FillRule::NonZero,
        },
        background: BackgroundPaint::Solid(Hsla {
            h: 0.0,
            s: 1.0,
            l: 0.5,
            a: 1.0,
        }),
    };
    let scene = scene_of(vec![
        DisplayItem::PushPathClip {
            bounds: rect(4.0, 4.0, 30.0, 30.0),
            path: Arc::new(path),
        },
        quad(rect(4.0, 4.0, 30.0, 30.0), CornerRadii::default()),
        DisplayItem::PopClip,
    ]);
    let (commands, _, report) = lowering.commands(&scene, SIZE, 1.0, aqua_protocol::Instant::ZERO);
    let plan =
        aqua_graph::plan_paint(aqua_graph::Extent::new(64, 48), Oklch::BLACK, &commands).unwrap();
    let mut backend = aqua_gpu_ref::RefBackend::new();
    let frame = aqua_gpu_ref::conformance::render(&mut backend, &plan).unwrap();
    assert!(
        frame.rgba8.chunks(4).all(|pixel| pixel[0] < 64),
        "content showed through a failed path clip"
    );
    assert!(report.unsupported() > 0);
}
