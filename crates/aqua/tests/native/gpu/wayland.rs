use aqua_core::Oklch;
use aqua_graph::{plan_paint, Coverage, Glyph, GlyphRun, PaintCommand, Quad, TextureHandle};
use aqua_shell_wayland::testing::{capture, Compositor};
use aqua_shell_wayland::{FrameWait, WindowOptions};

use super::*;

#[test]
fn renderer_selection_honors_the_lease_and_explicit_adapter_requests() {
    use AdapterPreference::{Any, Hardware, Named, Software};
    assert_eq!(preference(true, None, &Any, None), Preference::Automatic);
    assert_eq!(
        preference(true, None, &Any, Some("0")),
        Preference::Automatic
    );
    assert_eq!(
        preference(true, None, &Any, Some("TRUE")),
        Preference::Direct
    );
    for adapter in [Hardware, Software, Named("amd".into())] {
        assert_eq!(
            preference(true, None, &adapter, Some("1")),
            Preference::Vulkan
        );
    }
    assert_eq!(
        preference(true, Some("software"), &Any, None),
        Preference::Direct
    );
    assert_eq!(
        preference(false, Some("software"), &Any, None),
        Preference::Vulkan
    );
    assert_eq!(
        preference(true, Some("vulkan"), &Any, Some("1")),
        Preference::Vulkan
    );
}

#[test]
fn an_effect_switches_the_surface_to_vulkan_without_losing_a_resident_glyph() {
    let Some(compositor) = Compositor::start() else {
        return;
    };
    compositor.attach().unwrap();
    let app = "org.aqua.Promotion";
    compositor
        .command(&format!("for_window [app_id=\"^{app}$\"] floating enable"))
        .unwrap();
    let shell = aqua_shell_wayland::Window::create(&WindowOptions {
        app_id: Some(aqua_shell::AppId::new(app).unwrap()),
        logical_size: (256.0, 160.0),
        ..WindowOptions::default()
    })
    .unwrap();
    let (width, height) = shell.inner_size();
    let extent = Extent::new(width, height);
    let lease = Rc::new(shell.surface_lease().unwrap());
    let fonts = SharedFonts::without_system_fonts();
    let _hub = match shared_hub(&fonts) {
        Ok(hub) => hub,
        Err(error) if std::env::var("AQUA_REQUIRE_GPU").as_deref() != Ok("1") => {
            eprintln!("Vulkan unavailable for the Wayland transition test: {error}");
            return;
        }
        Err(error) => panic!("{error}"),
    };
    let direct = Direct::new(Window {
        id: shell.id(),
        lease: lease.clone(),
        extent,
        alpha: Alpha::Opaque,
        fonts,
        recovery: RecoverySignal::default(),
        damage: Rc::default(),
    });
    let mut device = WindowDevice(Renderer::Direct(Box::new(direct)));
    let surface = SurfaceId(0);
    let handle = TextureHandle(7);
    for extent in [
        Extent::new(0, 4),
        Extent::new(4, 0),
        Extent::new(1, u32::MAX),
        Extent::new(u32::MAX, 1),
    ] {
        let result = device.upload(UploadBatch {
            textures: vec![TextureUpload {
                handle,
                op: TextureOp::Create {
                    extent,
                    format: TextureFormat::R8Unorm,
                },
            }],
        });
        assert!(matches!(result, Err(GpuError::UploadRejected(id)) if id == handle));
    }
    let mask = Extent::new(32, 32);
    let ops = [
        TextureOp::Create {
            extent: mask,
            format: TextureFormat::R8Unorm,
        },
        TextureOp::Write {
            region: TextureRegion {
                x: 0,
                y: 0,
                extent: mask,
            },
            data: vec![255; mask.texels() as usize],
        },
    ];
    device
        .upload(UploadBatch {
            textures: ops
                .into_iter()
                .map(|op| TextureUpload { handle, op })
                .collect(),
        })
        .unwrap();
    let center = ((width / 2) as f32, (height / 2) as f32);
    let text = PaintCommand::Glyphs(GlyphRun {
        ink: None,
        atlas: handle,
        coverage: Coverage::Exact,
        glyphs: vec![Glyph {
            bounds: mask.bounds().translate(center.0 - 16.0, center.1 - 16.0),
            texels: mask.bounds(),
            color: Oklch::WHITE,
        }]
        .into(),
    });
    let first = plan_paint(extent, Oklch::BLACK, std::slice::from_ref(&text)).unwrap();
    let effect = plan_paint(
        extent,
        Oklch::BLACK,
        &[
            PaintCommand::PushOpacity(0.5),
            PaintCommand::Quad(Quad {
                bounds: extent.bounds(),
                radius: 0.0,
                border_width: 0.0,
                fill: Oklch::BLACK,
                border_color: Oklch::TRANSPARENT,
            }),
            text,
            PaintCommand::PopOpacity,
        ],
    )
    .unwrap();
    for (plan, driver, value) in [
        (&first, false, 255),
        (&effect, true, 128),
        (&first, true, 255),
    ] {
        device
            .wait_for_frame_slot_with_hint(surface, PresentHint::Vsync)
            .unwrap();
        device.execute(plan, &FrameInputs::new(surface)).unwrap();
        assert_eq!(device.driver().is_some(), driver);
        if let Renderer::Direct(direct) = &device.0 {
            let pos = (width * (height / 2) + width / 2) as usize * 4;
            assert_eq!(&direct.frame.bytes()[pos..pos + 4], &[255; 4]);
        }
        device.present(surface, PresentHint::Vsync).unwrap();
        assert_eq!(
            lease.wait_ready(Duration::from_secs(2)).unwrap(),
            FrameWait::Ready
        );
        let rect = compositor.view_rect(app).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let image = capture(&compositor, false).unwrap();
            let pixel = image
                .bgra_at(
                    (rect.x + rect.width / 2) as u32,
                    (rect.y + rect.height / 2) as u32,
                )
                .unwrap();
            if pixel[..3].iter().all(|c| c.abs_diff(value) <= 1) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "expected {value}, found {pixel:?} in {rect:?} using Vulkan={driver}"
            );
        }
    }
}
