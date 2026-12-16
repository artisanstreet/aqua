use aqua_core::{Oklch, Rect};
use aqua_gpu_ref::frame::BgraFrame;
use aqua_gpu_ref::frame::Frame;
use aqua_gpu_ref::kernels::Kernels;
use aqua_gpu_ref::raster::to_rgba8;
use aqua_gpu_ref::sprites::Textures;
use aqua_graph::{
    plan_paint, Coverage, Extent, Glyph, GlyphRun, PaintCommand, Quad, TextureFormat, TextureHandle,
};
use aqua_protocol::GpuError;

fn block(bounds: Rect, radius: f32, alpha: f32) -> PaintCommand {
    PaintCommand::Quad(Quad {
        bounds,
        radius,
        border_width: radius * 0.25,
        fill: Oklch::from_srgb8(215, 33, 102, alpha),
        border_color: Oklch::from_srgb8(10, 210, 36, 0.75),
    })
}

fn text(x: f32, coverage: Coverage) -> PaintCommand {
    PaintCommand::Glyphs(GlyphRun {
        ink: None,
        atlas: TextureHandle(7),
        coverage,
        glyphs: vec![Glyph {
            bounds: Rect::from_edges(x, 2.0, x + 4.0, 5.0),
            texels: Rect::from_edges(1.0, 1.0, 5.0, 4.0),
            color: Oklch::from_srgb8(202, 213, 231, 0.9),
        }]
        .into(),
    })
}

fn assert_composite(frame: &mut BgraFrame, plan: &aqua_graph::FramePlan, textures: &Textures) {
    let expected = Frame::new(plan, textures, &Kernels::standard())
        .run()
        .unwrap();
    frame.render(plan, textures).unwrap();
    assert_eq!(frame.bytes().len(), plan.extent.texels() as usize * 4);
    let actual = frame.bytes().as_chunks::<4>().0;
    let expected = to_rgba8(&expected);
    for (bgra, rgba) in actual.iter().zip(expected.as_chunks::<4>().0) {
        for (actual, expected) in bgra.iter().zip([rgba[2], rgba[1], rgba[0], rgba[3]]) {
            assert!(
                actual.abs_diff(expected) <= 1,
                "BGRA {bgra:?}, reference RGBA {rgba:?}"
            );
        }
    }
}

#[test]
fn packed_compositing_matches_the_float_oracle_across_resizes_and_clipping() {
    let mut frame = BgraFrame::default();
    let mut textures = Textures::default();
    let atlas = TextureHandle(7);
    let size = Extent::new(6, 5);
    for (format, coverage) in [
        (TextureFormat::R8Unorm, Coverage::Text),
        (TextureFormat::Rgba8Unorm, Coverage::Subpixel),
        (TextureFormat::R8Unorm, Coverage::Exact),
    ] {
        textures.create(atlas, size, format).unwrap();
        let bytes = size.texels() * format.bytes_per_texel();
        let data: Vec<_> = (0..bytes).map(|index| (index * 43) as u8).collect();
        textures.write(atlas, 0, 0, size, &data).unwrap();
        for extent in [Extent::new(14, 9), Extent::new(7, 5), Extent::new(5, 7)] {
            let commands = [
                block(Rect::from_edges(-1.0, 1.0, 7.0, 9.0), 0.0, 1.0),
                block(Rect::from_edges(5.0, 0.5, 12.0, 7.5), 2.0, 0.7),
                PaintCommand::PushClip(Rect::from_edges(1.0, 0.0, 10.0, 6.0)),
                text(-1.0, coverage),
                text(7.0, coverage),
                PaintCommand::PopClip,
            ];
            let clear = Oklch::from_srgb8(30, 45, 68, 0.4);
            let plan = plan_paint(extent, clear, &commands).unwrap();
            assert_composite(&mut frame, &plan, &textures);
        }
    }
}

#[test]
fn replacing_a_frame_clears_uncovered_pixels_and_updates_text_tones() {
    let extent = Extent::new(8, 6);
    let atlas = TextureHandle(7);
    let mut textures = Textures::default();
    textures
        .create(atlas, extent, TextureFormat::R8Unorm)
        .unwrap();
    let data: Vec<_> = (0..extent.texels()).map(|i| (i * 59) as u8).collect();
    textures.write(atlas, 0, 0, extent, &data).unwrap();
    let mut frame = BgraFrame::default();
    for i in 0..42 {
        let color = Oklch::from_srgb8((i / 2 * 11) as u8, 11, 220, 0.75);
        let x = if i % 7 == 0 { 0.25 } else { 1.0 };
        let text = PaintCommand::Glyphs(GlyphRun {
            ink: None,
            atlas,
            coverage: Coverage::Text,
            glyphs: vec![Glyph {
                bounds: Rect::from_edges(x, 1.0, x + 5.0, 4.0),
                texels: Rect::from_edges(1.0, 1.0, 6.0, 4.0),
                color,
            }]
            .into(),
        });
        let background = match i % 3 {
            0 => block(extent.bounds(), 0.0, 1.0),
            1 => block(extent.bounds(), 0.0, 0.45),
            _ => block(extent.bounds(), 2.0, 1.0),
        };
        let mut plan = plan_paint(extent, Oklch::TRANSPARENT, &[background, text]).unwrap();
        plan.text_tone = if i % 2 == 0 {
            aqua_graph::ToneCurve::EXACT
        } else {
            aqua_graph::ToneCurve::native()
        };
        assert_composite(&mut frame, &plan, &textures);
    }
}

#[test]
fn reusing_opaque_fills_handles_replacement_and_partial_clips() {
    let extent = Extent::new(64, 12);
    let textures = Textures::default();
    let mut frame = BgraFrame::default();
    for offset in [0, 7, 0] {
        let mut commands = Vec::new();
        for x in 0..64u8 {
            let tone = 3 * (x + offset);
            let fill = Oklch::from_srgb8(tone, 210 - tone, 53, 1.0);
            for y in [0.0, 6.0] {
                let x = f32::from(x);
                commands.push(PaintCommand::Quad(Quad {
                    bounds: Rect::from_edges(x, y - 1.0, x + 1.0, y + 7.0),
                    radius: 0.0,
                    border_width: 0.0,
                    fill,
                    border_color: Oklch::TRANSPARENT,
                }));
            }
        }
        let plan = plan_paint(extent, Oklch::TRANSPARENT, &commands).unwrap();
        assert_composite(&mut frame, &plan, &textures);
    }
}

#[test]
fn invalid_atlases_and_group_effects_require_the_full_renderer() {
    let size = Extent::new(12, 10);
    let mut frame = BgraFrame::default();
    let mut textures = Textures::default();
    let clear = Oklch::TRANSPARENT;
    let glyphs = plan_paint(size, clear, &[text(1.0, Coverage::Text)]).unwrap();
    assert!(matches!(
        frame.render(&glyphs, &textures),
        Err(GpuError::UnknownTexture(TextureHandle(7)))
    ));
    textures
        .create(TextureHandle(7), Extent::new(2, 2), TextureFormat::R8Unorm)
        .unwrap();
    assert!(matches!(
        frame.render(&glyphs, &textures),
        Err(GpuError::Unsupported(_))
    ));
    let group = plan_paint(
        size,
        clear,
        &[
            PaintCommand::PushOpacity(0.5),
            block(size.bounds(), 0.0, 1.0),
            block(size.bounds(), 2.0, 1.0),
            PaintCommand::PopOpacity,
        ],
    )
    .unwrap();
    assert!(matches!(
        frame.render(&group, &textures),
        Err(GpuError::Unsupported(_))
    ));
    frame
        .render(&plan_paint(size, clear, &[]).unwrap(), &textures)
        .unwrap();
    assert!(frame.bytes().iter().all(|value| *value == 0));
}
