use aqua::render::lower::{Lowering, RecoverySignal};
use aqua::ui::Text;
use aqua::UiApp;
use aqua_core::geometry::{CornerRadii, Insets, Rect};
use aqua_core::scene::{DisplayItem, ShadowLayer};
use aqua_core::{Oklch, Size};
use aqua_gpu_ref::RefBackend;
use aqua_graph::{Extent, FramePlan};
use aqua_protocol::{
    Feedback, FrameInputs, FrameReport, GpuBackend, GpuCapabilities, GpuError, GpuReadback,
    Instant, PresentHint, PresentTimes, RecoveryReport, RenderCommand, RenderInput, SceneDiff,
    SurfaceId, SurfacePixels, SurfaceTarget, UploadBatch,
};
use aqua_runtime::{emit_scene_diff, RenderSide};
use aqua_text::{SharedFonts, SharedRuns};
use aqua_transport::{GpuRenderHost, HostConfig, Inspector, RenderHost, SharedClock};

struct Flaky {
    inner: RefBackend,
    fail_next: bool,
    waits: Arc<Mutex<Vec<PresentHint>>>,
    curve_stores: Vec<aqua_graph::TextureHandle>,
    released: Vec<aqua_graph::TextureHandle>,
}

impl Flaky {
    fn new() -> Self {
        let mut inner = RefBackend::new();
        aqua::render::transition::register(inner.kernels_mut());
        Self {
            inner,
            fail_next: false,
            waits: Arc::default(),
            curve_stores: Vec::new(),
            released: Vec::new(),
        }
    }
}

impl GpuBackend for Flaky {
    type Error = GpuError;

    fn capabilities(&self) -> &GpuCapabilities {
        self.inner.capabilities()
    }

    fn create_surface(&mut self, target: SurfaceTarget) -> Result<SurfaceId, GpuError> {
        self.inner.create_surface(target)
    }

    fn upload(&mut self, batch: UploadBatch) -> Result<(), GpuError> {
        for upload in &batch.textures {
            match upload.op {
                aqua_protocol::TextureOp::Create {
                    format: aqua_graph::TextureFormat::Rgba32Float,
                    ..
                } => self.curve_stores.push(upload.handle),
                aqua_protocol::TextureOp::Release => self.released.push(upload.handle),
                _ => {}
            }
        }
        self.inner.upload(batch)
    }

    fn execute(&mut self, plan: &FramePlan, inputs: &FrameInputs) -> Result<FrameReport, GpuError> {
        match std::mem::take(&mut self.fail_next) {
            true => Err(GpuError::DeviceFailure("injected loss".into())),
            false => self.inner.execute(plan, inputs),
        }
    }

    fn present(&mut self, surface: SurfaceId, hint: PresentHint) -> Result<PresentTimes, GpuError> {
        self.inner.present(surface, hint)
    }

    fn recover(&mut self) -> Result<RecoveryReport, GpuError> {
        self.inner = RefBackend::new();
        aqua::render::transition::register(self.inner.kernels_mut());
        self.inner.recover()
    }

    fn resize_surface(&mut self, surface: SurfaceId, extent: Extent) -> Result<(), GpuError> {
        self.inner.resize_surface(surface, extent)
    }

    fn destroy_surface(&mut self, surface: SurfaceId) -> Result<(), GpuError> {
        self.inner.destroy_surface(surface)
    }

    fn wait_for_frame_slot_with_hint(
        &mut self,
        _surface: SurfaceId,
        hint: PresentHint,
    ) -> Result<(), GpuError> {
        self.waits.lock().unwrap().push(hint);
        Ok(())
    }
}

#[test]
fn frame_mode_is_selected_before_acquiring_the_slot() {
    let (diff, fonts, runs, _app) = workload();
    let mut side = RenderSide::new();
    let frame = start(&mut side, diff);
    let mut backend = Flaky::new();
    let waits = backend.waits.clone();
    let extent = Extent {
        width: 160,
        height: 64,
    };
    let surface = backend
        .create_surface(SurfaceTarget::Offscreen(extent))
        .unwrap();
    let (_sender, receiver) = std::sync::mpsc::channel();
    let stats = Arc::new(RenderStats::default());
    stats.immediate.store(true, Ordering::Relaxed);
    let mut frames = GpuFrames::new(
        backend,
        surface,
        extent,
        Lowering::new(fonts, runs),
        receiver,
        stats.clone(),
    );
    frames.wait_frame();
    assert_eq!(*waits.lock().unwrap(), [PresentHint::Immediate]);
    assert_eq!(
        frames.present(&mut side, frame),
        [Feedback::Presented(frame)]
    );
    stats.immediate.store(false, Ordering::Relaxed);
    frames.wait_frame();
    assert_eq!(
        *waits.lock().unwrap(),
        [PresentHint::Immediate, PresentHint::Vsync]
    );
}

impl GpuReadback for Flaky {
    fn read_surface(&mut self, surface: SurfaceId) -> Result<SurfacePixels, GpuError> {
        self.inner.read_surface(surface)
    }
}

type Host = GpuRenderHost<Flaky, Lowering, SharedClock>;

const SIZE: Size = Size { w: 160.0, h: 64.0 };

fn workload() -> (SceneDiff, SharedFonts, SharedRuns, UiApp) {
    let fonts = SharedFonts::new();
    let runs = SharedRuns::new();
    let mut app = UiApp::new(fonts.clone(), runs.clone());
    app.mount(|_| Text::new("Host path").build()).unwrap();
    app.set_viewport(SIZE.w, SIZE.h, 1.0);
    app.build_frame().unwrap();
    let extra = [
        DisplayItem::Quad {
            bounds: Rect {
                x: 4.0,
                y: 40.0,
                w: 60.0,
                h: 20.0,
            },
            corners: CornerRadii {
                top_left: 8.0,
                top_right: 0.0,
                bottom_right: 0.0,
                bottom_left: 0.0,
            },
            fill: Oklch::from_srgb8(0, 0, 255, 1.0),
            border_widths: Insets::uniform(1.0),
            border_color: Oklch::WHITE,
            dashed: true,
        },
        DisplayItem::Shadow {
            bounds: Rect {
                x: 80.0,
                y: 36.0,
                w: 60.0,
                h: 24.0,
            },
            corners: CornerRadii::uniform(4.0),
            layer: ShadowLayer {
                dx: 0.0,
                dy: 0.0,
                blur: 6.0,
                spread: 0.0,
                inset: true,
                color: Oklch::BLACK,
            },
        },
    ];
    extra.into_iter().for_each(|item| {
        app.scene_mut().insert(item);
    });
    let diff = emit_scene_diff(app.scene_mut());
    (diff, fonts, runs, app)
}

fn host(fonts: SharedFonts, runs: SharedRuns, signal: RecoverySignal) -> (Host, Inspector) {
    let inspector = Inspector::new();
    let lowering = Lowering::new(fonts, runs).with_recovery(signal);
    let host = GpuRenderHost::new(
        Flaky::new(),
        lowering,
        SharedClock::default(),
        HostConfig::offscreen(Oklch::BLACK),
    )
    .with_inspector(inspector.clone());
    (host, inspector)
}

fn start(side: &mut RenderSide, diff: SceneDiff) -> u64 {
    let output = side.step(RenderInput {
        commands: vec![
            RenderCommand::Viewport {
                size: SIZE,
                scale: 1.0,
            },
            RenderCommand::Scene(diff),
        ],
        feedback: Vec::new(),
        present_at: Instant::ZERO,
    });
    output.frame.expect("a frame is due")
}

fn glyph_pixels(host: &mut Host) -> usize {
    let surface = host.surface().unwrap();
    let pixels = host.backend_mut().read_surface(surface).unwrap();
    pixels
        .rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| pixel[3] > 32)
        .count()
}

#[test]
fn the_editor_class_workload_presents_with_nothing_unsupported_and_reports_its_counters() {
    let (diff, fonts, runs, _app) = workload();
    let (mut host, inspector) = host(fonts, runs, RecoverySignal::default());
    let mut side = RenderSide::new();
    let frame = start(&mut side, diff);
    assert_eq!(
        host.execute(&mut side, frame),
        vec![Feedback::Presented(frame)]
    );
    let snapshot = inspector.snapshot();
    let record = snapshot.last.expect("a frame record");
    assert_eq!(record.unsupported_items, 0);
    assert!(record.glyphs > 0 && record.commands > 3);
    assert!(glyph_pixels(&mut host) > 200);
    assert_eq!(host.counters().presented, 1);
    assert_eq!(host.counters().failed, 0);
}

#[test]
fn a_lost_device_clears_the_atlas_so_the_next_frame_uploads_it_again() {
    let (diff, fonts, runs, _app) = workload();
    let (mut host, _) = host(fonts, runs, RecoverySignal::default());
    let mut side = RenderSide::new();
    let frame = start(&mut side, diff);
    host.execute(&mut side, frame);
    let steady = host.execute(&mut side, frame + 1);
    assert_eq!(steady, vec![Feedback::Presented(frame + 1)]);
    let before = glyph_pixels(&mut host);

    host.backend_mut().fail_next = true;
    let lost = host.execute(&mut side, frame + 2);
    assert_eq!(lost, vec![Feedback::DeviceLost]);
    let recovered = host.execute(&mut side, frame + 3);
    assert!(recovered.contains(&Feedback::DeviceRecovered));
    assert!(recovered.contains(&Feedback::Presented(frame + 3)));
    assert_eq!(glyph_pixels(&mut host), before);
}

#[test]
fn an_explicit_trim_request_releases_unused_atlas_pages_between_frames() {
    let (diff, fonts, runs, _app) = workload();
    let (mut host, _) = host(fonts, runs, RecoverySignal::default());
    let mut side = RenderSide::new();
    let frame = start(&mut side, diff);
    host.execute(&mut side, frame);
    let blank = SceneDiff {
        fills: Vec::new(),
        srgba_fills: Vec::new(),
        upserts: Vec::new(),
        order: Some(Vec::new()),
    };
    let cleared = side.step(RenderInput {
        commands: vec![RenderCommand::Scene(blank)],
        feedback: Vec::new(),
        present_at: Instant::ZERO,
    });
    host.execute(&mut side, cleared.frame.unwrap_or(frame + 1));
    assert!(host.trim().is_empty());
    let trimmed = host.counters().trimmed;
    assert!(trimmed > 0, "{trimmed}");
}
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use aqua::render::host::{FrameTarget, GpuFrames, RenderStats};

#[test]
fn full_trim_flushes_curve_releases_before_idle_and_theme_changes_rebuild_safely() {
    use aqua_core::vector::VectorSource;
    use aqua_scene::Scene;
    use std::time::Duration;
    let mut scene = Scene::new();
    scene.insert(DisplayItem::Vector {
        bounds: Rect { x: 10.0, y: 10.0, w: 40.0, h: 40.0 },
        source: VectorSource::svg(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 40 40"><path d="M 0 0 H 40 V 40 H 0 Z" fill="white"/></svg>"#),
        opacity: 1.0,
    });
    let clock = SharedClock::default();
    let mut host = GpuRenderHost::new(
        Flaky::new(),
        Lowering::new(SharedFonts::new(), SharedRuns::new()),
        clock.clone(),
        HostConfig::offscreen(Oklch::BLACK),
    );
    let mut side = RenderSide::new();
    let frame = start(&mut side, emit_scene_diff(&mut scene));
    clock.set(Instant::from_secs_f64(1.0));
    assert!(host
        .execute(&mut side, frame)
        .contains(&Feedback::Presented(frame)));
    let surface = host.surface().unwrap();
    let before = host.backend_mut().read_surface(surface).unwrap();
    let stores = host.backend().curve_stores.clone();
    assert!(!stores.is_empty());
    assert!(host.trim().is_empty());
    assert!(stores
        .iter()
        .all(|store| host.backend().released.contains(store)));
    clock.set(Instant::from_secs_f64(2.0));
    assert!(host
        .execute(&mut side, frame + 1)
        .contains(&Feedback::Presented(frame + 1)));
    host.lowering_mut()
        .begin_transition(aqua::render::transition::Settings {
            duration: Duration::from_millis(200),
            band: 0.2,
            tint: [0.0; 4],
            sweep: aqua::render::transition::Sweep::Soft,
        });
    clock.set(Instant::from_secs_f64(3.0));
    assert!(host
        .execute(&mut side, frame + 2)
        .contains(&Feedback::Presented(frame + 2)));
    clock.set(Instant::from_secs_f64(4.0));
    assert!(host
        .execute(&mut side, frame + 3)
        .contains(&Feedback::Presented(frame + 3)));
    assert_eq!(host.backend_mut().read_surface(surface).unwrap(), before);
    assert!(host.backend().curve_stores.len() > stores.len());
}

#[test]
fn memory_pressure_while_drawing_evicts_glyphs_without_the_idle_release() {
    use aqua_core::vector::VectorSource;
    use std::cell::Cell;
    use std::rc::Rc;
    const MAINTENANCE_FRAMES: u64 = 900;
    let extent = Extent {
        width: SIZE.w as u32,
        height: SIZE.h as u32,
    };
    let mut scene = aqua_scene::Scene::new();
    scene.insert(DisplayItem::Vector {
        bounds: Rect { x: 0.0, y: 0.0, w: 8.0, h: 8.0 },
        source: VectorSource::svg(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><path d="M 0 0 H 8 V 8 H 0 Z" fill="white"/></svg>"#),
        opacity: 1.0,
    });
    let mut side = RenderSide::new();
    let first = start(&mut side, emit_scene_diff(&mut scene));
    let mut backend = Flaky::new();
    let surface = backend
        .create_surface(SurfaceTarget::Offscreen(extent))
        .unwrap();
    let (_externals, receiver) = std::sync::mpsc::channel();
    let (maintained, released) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    let (maintaining, releasing) = (maintained.clone(), released.clone());
    let mut frames = GpuFrames::new(
        backend,
        surface,
        extent,
        Lowering::new(SharedFonts::new_lazy(), SharedRuns::new()),
        receiver,
        Arc::new(RenderStats::default()),
    )
    .with_pressure(|_| true)
    .with_maintenance(move |_| maintaining.set(maintaining.get() + 1))
    .with_idle_release(move |_| releasing.set(releasing.get() + 1));
    for frame in first..first + MAINTENANCE_FRAMES {
        assert!(frames.backend().released.is_empty());
        assert_eq!(
            frames.present(&mut side, frame),
            [Feedback::Presented(frame)]
        );
    }
    assert!(!frames.backend().released.is_empty());
    assert!(frames.trim_in().is_some_and(|after| !after.is_zero()));
    assert_eq!((maintained.get(), released.get()), (1, 0));

    assert!(frames.trim().is_empty());
    assert_eq!((maintained.get(), released.get()), (2, 1));
}

struct Damaged {
    frames: GpuFrames<RefBackend>,
    side: RenderSide,
    stats: Arc<RenderStats>,
    externals: std::sync::mpsc::Sender<aqua::render::link::ExternalUpdate>,
    frame: u64,
}

impl Damaged {
    fn new(items: Vec<DisplayItem>) -> Self {
        let mut scene = aqua_scene::Scene::new();
        items.into_iter().for_each(|item| {
            scene.insert(item);
        });
        let mut side = RenderSide::new();
        let frame = start(&mut side, emit_scene_diff(&mut scene));
        let mut backend = RefBackend::new();
        let extent = Extent {
            width: SIZE.w as u32,
            height: SIZE.h as u32,
        };
        let surface = backend
            .create_surface(SurfaceTarget::Offscreen(extent))
            .unwrap();
        let (externals, receiver) = std::sync::mpsc::channel();
        let stats = Arc::new(RenderStats::default());
        let runs = SharedRuns::new();
        let frames = GpuFrames::new(
            backend,
            surface,
            extent,
            Lowering::new(SharedFonts::new(), runs.clone()),
            receiver,
            stats.clone(),
        )
        .with_damage(std::rc::Rc::default(), runs);
        Self {
            frames,
            side,
            stats,
            externals,
            frame,
        }
    }

    fn present(&mut self) -> (u64, u64) {
        let full = self.stats.full_frames.load(Ordering::Relaxed);
        let pixels = self.stats.damaged_pixels.load(Ordering::Relaxed);
        assert_eq!(
            self.frames.present(&mut self.side, self.frame),
            [Feedback::Presented(self.frame)]
        );
        self.frame += 1;
        (
            self.stats.full_frames.load(Ordering::Relaxed) - full,
            self.stats.damaged_pixels.load(Ordering::Relaxed) - pixels,
        )
    }
}

fn tile(x: f32) -> DisplayItem {
    DisplayItem::Quad {
        bounds: Rect {
            x,
            y: 10.0,
            w: 20.0,
            h: 20.0,
        },
        corners: CornerRadii::uniform(2.0),
        fill: Oklch::from_srgb8(200, 90, 40, 1.0),
        border_widths: Insets::uniform(0.0),
        border_color: Oklch::TRANSPARENT,
        dashed: false,
    }
}

#[test]
fn a_new_clear_colour_repaints_the_whole_frame_it_arrives_in() {
    let mut rig = Damaged::new(vec![tile(10.0)]);
    rig.present();
    assert_eq!(rig.present().0, 0);
    rig.externals
        .send(aqua::render::link::ExternalUpdate::Clear(
            Oklch::from_srgb8(20, 60, 120, 1.0),
        ))
        .unwrap();
    assert_eq!(rig.present().0, 1);
    assert_eq!(rig.present().0, 0);
}

#[test]
fn turning_on_reduced_motion_repaints_the_whole_frame_it_arrives_in() {
    let mut rig = Damaged::new(vec![tile(10.0)]);
    rig.present();
    assert_eq!(rig.present().0, 0);
    rig.externals
        .send(aqua::render::link::ExternalUpdate::ReducedMotion(true))
        .unwrap();
    assert_eq!(rig.present().0, 1);
}

#[test]
fn a_refreshed_image_is_repainted_in_the_frame_it_arrives_in() {
    let picture = Rect {
        x: 80.0,
        y: 8.0,
        w: 40.0,
        h: 30.0,
    };
    let mut rig = Damaged::new(vec![
        tile(10.0),
        DisplayItem::External {
            bounds: picture,
            layer: 5,
            opacity: 1.0,
            rounded_clip: 0.0,
        },
    ]);
    let image = |shade: u8| {
        aqua::render::link::ExternalUpdate::whole_image(
            5,
            4,
            4,
            std::sync::Arc::from([shade, 40, 40, 255].repeat(16)),
        )
    };
    rig.externals.send(image(30)).unwrap();
    rig.present();
    assert_eq!(rig.present(), (0, 1));
    rig.externals.send(image(230)).unwrap();
    let (full, pixels) = rig.present();
    assert_eq!(full, 0);
    assert!(pixels >= (picture.w * picture.h) as u64, "{pixels}");
    assert!(pixels < (SIZE.w * SIZE.h) as u64 / 2, "{pixels}");
}
