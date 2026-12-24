use aqua_core::geometry::Rect;
use aqua_core::Oklch;
use aqua_graph::{Pass, SolidColor, SolidInstance};

use super::*;
use crate::hal::selection::AdapterPreference;
use crate::hal::{Descriptors, DeviceOptions, Error as DeviceError, Validation};
use crate::scene::dxc::ShaderCompiler;
use crate::scene::formats::SurfaceFormat;
use crate::scene::frames::Frames;

#[test]
fn partial_repaint_preserves_outside_pixels_when_initial_clear_is_folded() {
    let options = DeviceOptions {
        preference: AdapterPreference::Software,
        validation: Validation::On,
        descriptors: Descriptors::Automatic,
    };
    let device = match Device::create(&options) {
        Ok(device) => device,
        Err(
            DeviceError::NoAdapter { .. }
            | DeviceError::Loader(_)
            | DeviceError::MissingLayer { .. },
        ) => return,
        Err(error) => panic!("failed to create Vulkan device: {error}"),
    };
    let extent = Extent {
        width: 32,
        height: 32,
    };
    let format = SurfaceFormat::Bgra8Unorm;
    let compiler = RuntimeCompiler::load(&ShaderCompiler::Disabled);
    let mut renderer =
        SceneRenderer::new(&device, None, SceneOptions::default(), compiler).unwrap();
    let mut frames = Frames::new(&device, false).unwrap();
    let textures = PersistentTextures::new(&device);
    let surface = Image::new(
        &device,
        ImageDesc {
            extent,
            format: format.vulkan(),
            usage: vk::ImageUsageFlags::COLOR_ATTACHMENT
                | vk::ImageUsageFlags::SAMPLED
                | vk::ImageUsageFlags::TRANSFER_SRC
                | vk::ImageUsageFlags::TRANSFER_DST,
            label: "repaint_test_surface",
            kind: LedgerKind::Texture,
            bytes: extent.texels() * format.texel_bytes(),
        },
    )
    .unwrap();

    let red = Oklch::from_hex("#d62828").unwrap();
    let frame1 = FramePlan {
        extent,
        clear: red,
        textures: vec![],
        passes: vec![],
        heap_bytes: 0,
        final_barriers: vec![],
        text_tone: Default::default(),
    };
    let ring = renderer.prepare(&frame1);
    let mut frame = frames.begin(ring).unwrap();
    let stats1 = renderer
        .record(&mut frame, &frame1, surface.as_ref(), &textures, None)
        .unwrap();
    frame.submit().unwrap();
    assert_eq!(stats1.render_passes, 1);

    let before = frames
        .read_image(surface.as_ref(), format.texel_bytes())
        .unwrap();
    let before_rgba = format.to_rgba8(&before, extent.width as usize, extent.height as usize);
    let pixel = |buf: &[u8], x: usize, y: usize| -> [u8; 4] {
        let idx = (y * extent.width as usize + x) * 4;
        buf[idx..idx + 4].try_into().unwrap()
    };
    let red_px = pixel(&before_rgba, 2, 2);
    assert!(
        red_px[0] > 180 && red_px[2] < 60,
        "expected red, got {red_px:?}"
    );

    let blue = Oklch::from_hex("#1d3557").unwrap();
    let green = Oklch::from_hex("#2a9d8f").unwrap();
    let yellow = Oklch::from_hex("#e9c46a").unwrap();
    let frame2 = FramePlan {
        extent,
        clear: blue,
        textures: vec![],
        heap_bytes: 0,
        final_barriers: vec![],
        text_tone: Default::default(),
        passes: vec![
            Pass {
                kind: PassKind::Solids {
                    instances: vec![SolidInstance {
                        bounds: Rect {
                            x: 0.0,
                            y: 0.0,
                            w: 16.0,
                            h: 32.0,
                        },
                        fill: SolidColor::Oklch(green),
                    }],
                },
                reads: vec![],
                writes: vec![TextureRef::Surface],
                load: LoadOp::Load,
                constants: vec![],
                barriers: vec![],
            },
            Pass {
                kind: PassKind::Solids {
                    instances: vec![SolidInstance {
                        bounds: Rect {
                            x: 16.0,
                            y: 16.0,
                            w: 16.0,
                            h: 16.0,
                        },
                        fill: SolidColor::Oklch(yellow),
                    }],
                },
                reads: vec![],
                writes: vec![TextureRef::Surface],
                load: LoadOp::Load,
                constants: vec![],
                barriers: vec![],
            },
        ],
    };
    let repaint = vk::Rect2D {
        offset: vk::Offset2D { x: 8, y: 8 },
        extent: vk::Extent2D {
            width: 16,
            height: 16,
        },
    };
    let ring = renderer.prepare(&frame2);
    let mut frame = frames.begin(ring).unwrap();
    let stats2 = renderer
        .record(
            &mut frame,
            &frame2,
            surface.as_ref(),
            &textures,
            Some(repaint),
        )
        .unwrap();
    frame.submit().unwrap();
    assert_eq!(stats2.passes, 2);
    assert_eq!(
        stats2.render_passes, 1,
        "initial clear + two LoadOp::Load surface passes must coalesce into 1 render pass"
    );

    let after = frames
        .read_image(surface.as_ref(), format.texel_bytes())
        .unwrap();
    let after_rgba = format.to_rgba8(&after, extent.width as usize, extent.height as usize);

    for &(x, y) in &[(2, 2), (2, 16), (28, 2), (28, 28), (12, 4), (18, 28)] {
        assert_eq!(
            pixel(&after_rgba, x, y),
            red_px,
            "pixel ({x}, {y}) outside repaint must stay untouched"
        );
    }
    let inside_green = pixel(&after_rgba, 12, 12);
    assert!(
        inside_green[1] > 120 && inside_green[0] < 80,
        "expected green at (12, 12), got {inside_green:?}"
    );
    let inside_blue = pixel(&after_rgba, 20, 10);
    assert!(
        inside_blue[2] > 60 && inside_blue[0] < 50,
        "expected blue clear at (20, 10), got {inside_blue:?}"
    );
    let inside_yellow = pixel(&after_rgba, 20, 20);
    assert!(
        inside_yellow[0] > 180 && inside_yellow[1] > 150,
        "expected yellow at (20, 20), got {inside_yellow:?}"
    );

    assert!(device.validating());
    let errors = device.validation_errors();
    assert!(errors.is_empty(), "validation errors: {errors:?}");
}

fn validating_device() -> Option<Arc<Device>> {
    let options = DeviceOptions {
        preference: AdapterPreference::Software,
        validation: Validation::On,
        descriptors: Descriptors::Automatic,
    };
    match Device::create(&options) {
        Ok(device) => Some(device),
        Err(
            DeviceError::NoAdapter { .. }
            | DeviceError::Loader(_)
            | DeviceError::MissingLayer { .. },
        ) => None,
        Err(error) => panic!("failed to create Vulkan device: {error}"),
    }
}

fn render_case(
    device: &Arc<Device>,
    renderer: &mut SceneRenderer,
    frames: &mut Frames,
    case: &aqua_gpu_ref::conformance::Case,
    usage: vk::ImageUsageFlags,
) -> Vec<u8> {
    let format = SurfaceFormat::Bgra8Unorm;
    let extent = case.plan.extent;
    let surface = Image::new(
        device,
        ImageDesc {
            extent,
            format: format.vulkan(),
            usage,
            label: "mirror_test_surface",
            kind: LedgerKind::Texture,
            bytes: extent.texels() * format.texel_bytes(),
        },
    )
    .unwrap();
    let mut textures = PersistentTextures::new(device);
    let uploads = std::slice::from_ref(&case.uploads);
    let ring = renderer.prepare(&case.plan) + crate::scene::staging_bytes(uploads);
    let mut frame = frames.begin(ring).unwrap();
    textures.apply(&mut frame, uploads).unwrap();
    renderer
        .record(&mut frame, &case.plan, surface.as_ref(), &textures, None)
        .unwrap_or_else(|error| panic!("{}: {error}", case.name));
    frame.submit().unwrap();
    frames
        .read_image(surface.as_ref(), format.texel_bytes())
        .unwrap()
}

#[test]
fn passes_that_sample_a_surface_without_sampled_usage_read_a_mirror_of_it() {
    let Some(device) = validating_device() else {
        return;
    };
    let compiler = RuntimeCompiler::load(&ShaderCompiler::Disabled);
    let mut renderer =
        SceneRenderer::new(&device, None, SceneOptions::default(), compiler).unwrap();
    let mut frames = Frames::new(&device, false).unwrap();
    let attachment = vk::ImageUsageFlags::COLOR_ATTACHMENT
        | vk::ImageUsageFlags::TRANSFER_SRC
        | vk::ImageUsageFlags::TRANSFER_DST;
    let sampling: Vec<_> = aqua_gpu_ref::conformance::cases()
        .into_iter()
        .filter(|case| case.plan.passes.iter().any(samples_surface))
        .collect();
    assert!(
        sampling.len() >= 2,
        "the conformance suite samples the surface"
    );
    for case in &sampling {
        let sampled = render_case(
            &device,
            &mut renderer,
            &mut frames,
            case,
            attachment | vk::ImageUsageFlags::SAMPLED,
        );
        assert_eq!(
            renderer.mirror_bytes(),
            0,
            "{}: a sampled surface is read directly",
            case.name
        );
        let mirrored = render_case(&device, &mut renderer, &mut frames, case, attachment);
        let errors = device.validation_errors();
        assert!(
            errors.is_empty(),
            "{}: validation errors: {errors:?}",
            case.name
        );
        assert!(
            sampled == mirrored,
            "{}: reading through the mirror renders the same pixels",
            case.name
        );
        assert!(renderer.mirror_bytes() > 0, "{}", case.name);
        renderer.trim(&Trim {
            free_transients: true,
            ..Trim::default()
        });
    }
}

struct Backdrop {
    pixels: Vec<u8>,
    mirror_copies: u32,
}

fn render_backdrop(usage: vk::ImageUsageFlags, slack: u32) -> Option<Backdrop> {
    let device = validating_device()?;
    let case = aqua_gpu_ref::conformance::cases()
        .into_iter()
        .find(|case| case.name == "backdrop_blur_rounded")
        .expect("the backdrop_blur_rounded conformance case exists");
    let extent = case.plan.extent;
    let format = SurfaceFormat::Bgra8Unorm;
    let compiler = RuntimeCompiler::load(&ShaderCompiler::Disabled);
    let mut renderer =
        SceneRenderer::new(&device, None, SceneOptions::default(), compiler).unwrap();
    let mut frames = Frames::new(&device, false).unwrap();
    let mut textures = PersistentTextures::new(&device);
    let allocated = Extent {
        width: extent.width + slack,
        height: extent.height + slack,
    };
    let surface = Image::new(
        &device,
        ImageDesc {
            extent: allocated,
            format: format.vulkan(),
            usage: vk::ImageUsageFlags::COLOR_ATTACHMENT | usage,
            label: "mirror_test_surface",
            kind: LedgerKind::Texture,
            bytes: allocated.texels() * format.texel_bytes(),
        },
    )
    .unwrap();
    let shown = ImageRef {
        extent,
        sampling: Sampling::of(
            vk::ImageUsageFlags::COLOR_ATTACHMENT | usage,
            allocated,
            extent,
        ),
        ..surface.as_ref()
    };
    let uploads = [case.uploads.clone()];
    let ring = renderer.prepare(&case.plan) + crate::scene::staging_bytes(&uploads);
    let mut frame = frames.begin(ring).unwrap();
    textures.apply(&mut frame, &uploads).unwrap();
    let stats = renderer
        .record(&mut frame, &case.plan, shown, &textures, None)
        .unwrap();
    frame.submit().unwrap();
    let bytes = frames.read_image(shown, format.texel_bytes()).unwrap();
    let errors = device.validation_errors();
    assert!(errors.is_empty(), "validation errors: {errors:?}");
    Some(Backdrop {
        pixels: format.to_rgba8(&bytes, extent.width as usize, extent.height as usize),
        mirror_copies: stats.mirror_copies,
    })
}

const COPYABLE: vk::ImageUsageFlags = vk::ImageUsageFlags::from_raw(
    vk::ImageUsageFlags::TRANSFER_SRC.as_raw() | vk::ImageUsageFlags::TRANSFER_DST.as_raw(),
);

#[test]
fn a_backdrop_blur_over_a_surface_with_resize_slack_samples_the_shown_area_only() {
    let Some(exact) = render_backdrop(COPYABLE | vk::ImageUsageFlags::SAMPLED, 0) else {
        return;
    };
    let slack = render_backdrop(COPYABLE | vk::ImageUsageFlags::SAMPLED, 40)
        .expect("the same adapter opens twice");
    assert!(
        slack.pixels == exact.pixels,
        "the blur reads the shown area of an oversized surface"
    );
    assert!(slack.mirror_copies > 0);
}

#[test]
fn the_straight_alpha_fallback_preserves_color_and_makes_every_pixel_opaque() {
    let Some(device) = validating_device() else {
        return;
    };
    let extent = Extent::new(31, 17);
    let format = SurfaceFormat::Bgra8Unorm;
    let compiler = RuntimeCompiler::load(&ShaderCompiler::Disabled);
    let mut renderer =
        SceneRenderer::new(&device, None, SceneOptions::default(), compiler).unwrap();
    let mut frames = Frames::new(&device, false).unwrap();
    let textures = PersistentTextures::new(&device);
    let surface = Image::new(
        &device,
        ImageDesc {
            extent,
            format: format.vulkan(),
            usage: vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC,
            label: "opaque_fallback",
            kind: LedgerKind::Texture,
            bytes: extent.texels() * format.texel_bytes(),
        },
    )
    .unwrap();
    let clear = Oklch::from_srgb8(40, 120, 200, 0.5);
    let plan = aqua_graph::plan_paint(extent, clear, &[]).unwrap();
    let ring = renderer.prepare(&plan) + renderer.opaque_alpha_bytes();
    let mut frame = frames.begin(ring).unwrap();
    let target = surface.as_ref();
    renderer
        .record(&mut frame, &plan, target, &textures, None)
        .unwrap();
    renderer
        .force_opaque_alpha(&mut frame, target, None)
        .unwrap();
    frame.submit().unwrap();
    let pixels = frames.read_image(target, format.texel_bytes()).unwrap();
    for pixel @ [blue, green, red, alpha] in pixels.as_chunks::<4>().0 {
        assert_eq!(*alpha, 255, "{pixel:?}");
        assert!(
            blue.abs_diff(100) <= 1 && green.abs_diff(60) <= 1 && red.abs_diff(20) <= 1,
            "{pixel:?}"
        );
    }
    let errors = device.validation_errors();
    assert!(errors.is_empty(), "validation errors: {errors:?}");
}
