use std::sync::Arc;
use std::time::Duration;

use aqua::render::host::{DamageSlot, FrameTarget, GpuFrames, RenderStats, Repaint};
use aqua::render::lower::Lowering;
use aqua_core::scene::QuadPulse;
use aqua_core::shape::{ShapeProgram, ShapeTransition};
use aqua_core::{CornerRadii, DisplayItem, Insets, Oklch, Rect, Size};
use aqua_gpu_ref::RefBackend;
use aqua_graph::Extent;
use aqua_protocol::{GpuError, Instant, RenderCommand, RenderInput};
use aqua_runtime::{emit_scene_diff, RenderSide};
use aqua_scene::Scene;
use aqua_text::{SharedFonts, SharedRuns};

const EXTENT: Extent = Extent {
    width: 200,
    height: 100,
};

fn dot(x: f32) -> DisplayItem {
    DisplayItem::Quad {
        bounds: Rect {
            x,
            y: 10.0,
            w: 10.0,
            h: 10.0,
        },
        corners: CornerRadii::default(),
        fill: Oklch::WHITE,
        border_widths: Insets::uniform(0.0),
        border_color: Oklch::TRANSPARENT,
        dashed: false,
    }
}

fn paint(_: Rect, target: Rect, _: &[f32]) -> Vec<DisplayItem> {
    vec![dot(target.x)]
}

fn morph(target: f32) -> DisplayItem {
    DisplayItem::Shape {
        bounds: Rect {
            x: 0.0,
            y: 0.0,
            w: 200.0,
            h: 100.0,
        },
        damage: Rect {
            x: 0.0,
            y: 10.0,
            w: 60.0,
            h: 10.0,
        },
        program: Arc::new(ShapeProgram {
            name: "test.page-morph".into(),
            parameters: Arc::from([]),
            paint,
        }),
        target: Rect {
            x: target,
            y: 10.0,
            w: 10.0,
            h: 10.0,
        },
        transition: ShapeTransition {
            duration: Duration::from_secs(600),
            easing: [0.0, 0.0, 1.0, 1.0],
            vertical_reveal: false,
        },
    }
}

struct Page {
    frames: GpuFrames<RefBackend>,
    side: RenderSide,
    scene: Scene,
    _externals: std::sync::mpsc::Sender<aqua::render::link::ExternalUpdate>,
}

impl Page {
    fn new(place: impl FnOnce(GpuFrames<RefBackend>) -> GpuFrames<RefBackend>) -> Self {
        Self::with_presenter(place, || Ok(()))
    }

    fn with_presenter(
        place: impl FnOnce(GpuFrames<RefBackend>) -> GpuFrames<RefBackend>,
        mut present: impl FnMut() -> Result<(), GpuError> + Send + Sync + 'static,
    ) -> Self {
        let mut backend = RefBackend::new();
        let surface = backend
            .create_presented_surface(EXTENT, move |_| present())
            .expect("a presented surface");
        let (externals, receiver) = std::sync::mpsc::channel();
        let runs = SharedRuns::new();
        let stats = Arc::new(RenderStats::default());
        let frames = GpuFrames::new(
            backend,
            surface,
            EXTENT,
            Lowering::new(SharedFonts::new(), runs.clone()),
            receiver,
            stats,
        )
        .with_damage(DamageSlot::default(), runs)
        .with_repaint_probe(|_, _, damage| damage.iter().copied().reduce(Rect::union));
        let mut side = RenderSide::new();
        side.step(RenderInput {
            commands: vec![RenderCommand::Viewport {
                size: Size { w: 200.0, h: 100.0 },
                scale: 1.0,
            }],
            feedback: Vec::new(),
            present_at: Instant::from_nanos(1),
        });
        Self {
            frames: place(frames),
            side,
            scene: Scene::new(),
            _externals: externals,
        }
    }

    fn draw(&mut self) -> Repaint {
        let diff = emit_scene_diff(&mut self.scene);
        self.side.step(RenderInput {
            commands: vec![RenderCommand::Scene(diff)],
            feedback: Vec::new(),
            present_at: Instant::from_nanos(2),
        });
        self.frames.present(&mut self.side, 1);
        self.frames.repaint()
    }
}

fn pulsing(mut page: Page) -> Repaint {
    for item in [
        DisplayItem::PushQuadPulse(QuadPulse {
            start_ms: 0,
            period_ms: 1600,
            min_opacity: 0.4,
        }),
        dot(10.0),
        DisplayItem::PopQuadPulse,
    ] {
        page.scene.insert(item);
    }
    page.draw();
    page.draw();
    page.draw()
}

#[test]
fn a_small_pulse_rests_between_frames_on_a_page_that_recomposites_the_whole_canvas() {
    assert_eq!(pulsing(Page::new(|frames| frames)), Repaint::Animating);
    assert_eq!(pulsing(Page::new(GpuFrames::on_page)), Repaint::Heavy);
}

#[test]
fn a_morphing_shape_on_a_page_moves_at_the_display_rate() {
    let mut page = Page::new(GpuFrames::on_page);
    let shape = page.scene.insert(morph(0.0));
    page.draw();
    page.scene.update(shape, morph(50.0));
    page.draw();
    assert_eq!(page.draw(), Repaint::Animating);
    assert!(!page.frames.paced());
    assert_eq!(
        page.frames.animation_interval(Duration::from_millis(16)),
        Duration::ZERO
    );
}

#[test]
fn a_failed_present_on_a_static_page_schedules_recovery_without_new_input() {
    let mut page = Page::with_presenter(GpuFrames::on_page, || {
        Err(GpuError::DeviceFailure("canvas unavailable".to_owned()))
    });
    page.scene.insert(dot(10.0));
    page.draw();
    assert!(page.frames.maintenance_in().is_some());
}
