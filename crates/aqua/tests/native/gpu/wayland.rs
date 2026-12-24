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
    let mut device = WindowDevice {
        window: Window {
            id: shell.id(),
            lease: lease.clone(),
            extent,
            alpha: Alpha::Opaque,
            fonts,
            recovery: RecoverySignal::default(),
            damage: Rc::default(),
        },
        renderer: Renderer::Direct(Box::new(Direct::new(Gpu::Promotable))),
    };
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
    let background = Oklch::from_srgb8(20, 60, 220, 1.0);
    let first = plan_paint(extent, background, std::slice::from_ref(&text)).unwrap();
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
    let changed = mask.bounds().translate(center.0 - 16.0, center.1 - 16.0);
    for (plan, damage, driver, value) in [
        (&first, None, false, 255),
        (&effect, Some(changed), false, 128),
        (&effect, None, true, 128),
        (&first, None, true, 255),
    ] {
        *device.window.damage.borrow_mut() = damage.map(|rect| vec![rect]);
        device
            .wait_for_frame_slot_with_hint(surface, PresentHint::Vsync)
            .unwrap();
        device.execute(plan, &FrameInputs::new(surface)).unwrap();
        if let Renderer::Direct(direct) = &device.renderer
            && damage.is_none()
        {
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
                if damage.is_some() {
                    let outside = image
                        .bgra_at((rect.x + 8) as u32, (rect.y + 8) as u32)
                        .unwrap();
                    assert_eq!(
                        outside[..3],
                        [220, 60, 20],
                        "the culled frame retains the blue outside the glyph"
                    );
                    assert!(
                        !device.incremental_present(),
                        "the renderer needs a complete frame before promotion"
                    );
                }
                break;
            }
            assert!(
                Instant::now() < deadline,
                "expected {value}, found {pixel:?} in {rect:?} using Vulkan={driver}"
            );
        }
        assert_eq!(device.driver().is_some(), driver);
    }
}

#[test]
fn the_shm_renderer_presents_only_the_damaged_region_over_the_frame_it_showed() {
    let Some(compositor) = Compositor::start() else {
        return;
    };
    compositor.attach().unwrap();
    let app = "org.aqua.ShmDamage";
    compositor
        .command(&format!("for_window [app_id=\"^{app}$\"] floating enable"))
        .unwrap();
    let shell = aqua_shell_wayland::Window::create(&WindowOptions {
        app_id: Some(aqua_shell::AppId::new(app).unwrap()),
        logical_size: (200.0, 120.0),
        ..WindowOptions::default()
    })
    .unwrap();
    let (width, height) = shell.inner_size();
    let extent = Extent::new(width, height);
    let lease = Rc::new(shell.surface_lease().unwrap());
    let damage: DamageSlot = Rc::default();
    let mut device = WindowDevice {
        window: Window {
            id: shell.id(),
            lease: lease.clone(),
            extent,
            alpha: Alpha::Opaque,
            fonts: SharedFonts::without_system_fonts(),
            recovery: RecoverySignal::default(),
            damage: damage.clone(),
        },
        renderer: Renderer::Direct(Box::new(Direct::new(Gpu::Promotable))),
    };
    let surface = WINDOW_SURFACE;
    let fill = |color: &str| {
        plan_paint(
            extent,
            Oklch::from_hex(color).unwrap(),
            &[PaintCommand::Quad(Quad {
                bounds: extent.bounds(),
                radius: 0.0,
                border_width: 0.0,
                fill: Oklch::from_hex(color).unwrap(),
                border_color: Oklch::TRANSPARENT,
            })],
        )
        .unwrap()
    };
    let changed = Rect {
        x: 20.0,
        y: 10.0,
        w: 30.0,
        h: 20.0,
    };
    assert_eq!(
        device.repaint_bounds(surface, &[changed]),
        Some(extent.bounds()),
        "nothing was shown yet, so the whole window repaints"
    );
    let show = |device: &mut WindowDevice, plan: &FramePlan| {
        device
            .wait_for_frame_slot_with_hint(surface, PresentHint::Vsync)
            .unwrap();
        device.execute(plan, &FrameInputs::new(surface)).unwrap();
        device.present(surface, PresentHint::Vsync).unwrap();
        assert_eq!(
            lease.wait_ready(Duration::from_secs(2)).unwrap(),
            FrameWait::Ready
        );
    };
    let red = |pixel: [u8; 4]| pixel[2] > 150 && pixel[0] < 100;
    let blue = |pixel: [u8; 4]| pixel[0] > 150 && pixel[2] < 100;
    show(&mut device, &fill("#d62828"));
    let rect = compositor.view_rect(app).unwrap();
    let pixel_at = |x: f32, y: f32| {
        capture(&compositor, false)
            .unwrap()
            .bgra_at((rect.x + x as i32) as u32, (rect.y + y as i32) as u32)
            .unwrap()
    };
    let until = |what: &str, done: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !done() {
            assert!(Instant::now() < deadline, "{what}");
        }
    };
    until("the first frame reaches the screen", &|| {
        red(pixel_at(5.0, 5.0)) && red(pixel_at(30.0, 20.0))
    });
    assert_eq!(device.repaint_bounds(surface, &[changed]), Some(changed));
    *damage.borrow_mut() = Some(vec![changed]);
    show(&mut device, &fill("#2860d6"));
    until("the damaged region turns blue", &|| {
        blue(pixel_at(30.0, 20.0))
    });
    for (x, y) in [(5.0, 5.0), (100.0, 60.0), (19.0, 9.0), (51.0, 31.0)] {
        assert!(
            red(pixel_at(x, y)),
            "({x}, {y}) lies outside the damage and keeps the shown frame"
        );
    }
    assert!(device.set_hidden(true), "hiding releases the shm frames");
    assert_eq!(
        device.repaint_bounds(surface, &[changed]),
        Some(extent.bounds()),
        "after the shown frame was released the whole window repaints"
    );
}

#[test]
fn system_memory_reads_total_and_available_from_meminfo() {
    let meminfo = "MemTotal:       16000000 kB\nMemFree:          100000 kB\nMemAvailable:    1000000 kB\nBuffers:            1000 kB\n";
    let memory = system_memory(meminfo).unwrap();
    assert_eq!(memory.budget, 16_000_000 * 1024);
    assert_eq!(memory.usage, 15_000_000 * 1024);
    assert_eq!(pressure(memory), Pressure::Soft);
    assert_eq!(system_memory("MemTotal: 16000000 kB\n"), None);
}

#[test]
fn a_window_whose_every_adapter_was_lost_repeatedly_keeps_drawing_effects_in_shared_memory() {
    let Some(compositor) = Compositor::start() else {
        return;
    };
    compositor.attach().unwrap();
    let app = "org.aqua.ShmFallback";
    compositor
        .command(&format!("for_window [app_id=\"^{app}$\"] floating enable"))
        .unwrap();
    let shell = aqua_shell_wayland::Window::create(&WindowOptions {
        app_id: Some(aqua_shell::AppId::new(app).unwrap()),
        logical_size: (200.0, 120.0),
        ..WindowOptions::default()
    })
    .unwrap();
    let (width, height) = shell.inner_size();
    let extent = Extent::new(width, height);
    let lease = Rc::new(shell.surface_lease().unwrap());
    let window = Window {
        id: shell.id(),
        lease: lease.clone(),
        extent,
        alpha: Alpha::Opaque,
        fonts: SharedFonts::without_system_fonts(),
        recovery: RecoverySignal::default(),
        damage: Rc::default(),
    };
    let gpu = match window.open() {
        Ok(gpu) => gpu,
        Err(error) if std::env::var("AQUA_REQUIRE_GPU").as_deref() != Ok("1") => {
            eprintln!("Vulkan unavailable for the shm fallback test: {error}");
            return;
        }
        Err(error) => panic!("{error}"),
    };
    let software = gpu.handle.capabilities().features.software;
    let mut device = WindowDevice {
        window,
        renderer: Renderer::Vulkan(gpu),
    };
    let surface = WINDOW_SURFACE;
    let white = |bounds: aqua_core::Rect| {
        PaintCommand::Quad(Quad {
            bounds,
            radius: 0.0,
            border_width: 0.0,
            fill: Oklch::WHITE,
            border_color: Oklch::TRANSPARENT,
        })
    };
    let middle = aqua_core::Rect {
        x: width as f32 / 4.0,
        y: height as f32 / 4.0,
        w: width as f32 / 2.0,
        h: height as f32 / 2.0,
    };
    let effect = plan_paint(
        extent,
        Oklch::BLACK,
        &[
            PaintCommand::PushOpacity(0.5),
            white(extent.bounds()),
            white(middle),
            PaintCommand::PopOpacity,
        ],
    )
    .unwrap();
    assert!(
        !effect.textures.is_empty(),
        "group opacity needs an offscreen layer the packed renderer cannot draw"
    );
    let mut losses = 0;
    while device.driver().is_some() {
        losses += 1;
        assert!(
            losses <= 8,
            "the window kept recovering on adapters that were lost repeatedly"
        );
        device.driver().unwrap().inject_removal();
        assert!(device.execute(&effect, &FrameInputs::new(surface)).is_err());
        device
            .recover()
            .expect("recovery either rebuilds the device or falls back to shared memory");
    }
    if software {
        assert_eq!(losses, 3, "the only adapter is excluded on its third loss");
    }
    assert_eq!(device.capabilities().backend, "wayland-shm");
    device
        .wait_for_frame_slot_with_hint(surface, PresentHint::Vsync)
        .unwrap();
    device.execute(&effect, &FrameInputs::new(surface)).unwrap();
    device.present(surface, PresentHint::Vsync).unwrap();
    assert_eq!(
        lease.wait_ready(Duration::from_secs(2)).unwrap(),
        FrameWait::Ready
    );
    let rect = compositor.view_rect(app).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let pixel = capture(&compositor, false)
            .unwrap()
            .bgra_at(
                (rect.x + rect.width / 2) as u32,
                (rect.y + rect.height / 2) as u32,
            )
            .unwrap();
        if pixel[..3].iter().all(|channel| channel.abs_diff(128) <= 2) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "half-opaque white over black composes to 128, found {pixel:?}"
        );
    }
}
