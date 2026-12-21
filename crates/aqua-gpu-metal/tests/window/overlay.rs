use std::time::Duration;

use aqua_core::geometry::Rect;
use aqua_core::Oklch;
use aqua_gpu_metal::window::overlay::{
    ContentLayer, Lifted, Motion, Overlay, OverlayHost, OverlayKey,
};
use aqua_gpu_metal::window::{Alpha, LayerTarget, WindowBackend};
use aqua_graph::{plan_paint, Extent, PaintCommand};
use aqua_protocol::{FrameInputs, GpuBackend, GpuError, GpuReadback, PresentHint, SurfaceId};
use aqua_shell_appkit::LayerLease;

use super::support::{self, drive, quad, srgb, Flow, LeasePacer, RenderThread, LIMIT};

struct Host<'a> {
    backend: &'a mut WindowBackend,
    lease: LayerLease,
    generation: u32,
    renders: Vec<(SurfaceId, Vec<u8>, Vec<u8>)>,
    destroyed: Vec<SurfaceId>,
}

impl OverlayHost for Host<'_> {
    fn generation(&self) -> u32 {
        self.generation
    }

    fn create_surface(
        &mut self,
        layer: ContentLayer,
        extent: Extent,
    ) -> Result<SurfaceId, GpuError> {
        self.backend.create_layer_surface(
            LayerTarget {
                window: self.lease.window(),
                layer,
                extent,
            },
            Alpha::Premultiplied,
            Box::new(LeasePacer(self.lease.clone())),
        )
    }

    fn render(
        &mut self,
        surface: SurfaceId,
        extent: Extent,
        commands: &[PaintCommand],
    ) -> Result<(), GpuError> {
        let plan = plan_paint(extent, Oklch::TRANSPARENT, commands).expect("a layer plan");
        self.backend
            .wait_for_frame_slot_with_hint(surface, PresentHint::Vsync)?;
        self.backend.execute(&plan, &FrameInputs::new(surface))?;
        let drawn = self.backend.read_surface(surface)?.rgba8;
        self.backend.present(surface, PresentHint::Immediate)?;
        self.renders
            .push((surface, drawn, support::offscreen(&plan)));
        Ok(())
    }

    fn destroy_surface(&mut self, surface: SurfaceId) -> Result<(), GpuError> {
        self.destroyed.push(surface);
        self.backend.destroy_surface(surface)
    }
}

fn dot(color: Oklch) -> Vec<PaintCommand> {
    vec![quad(
        Rect {
            x: 4.0,
            y: 4.0,
            w: 24.0,
            h: 24.0,
        },
        color,
        12.0,
    )]
}

fn pulse(origin: [i32; 2], color: Oklch) -> Lifted {
    Lifted {
        key: OverlayKey {
            index: 1,
            generation: 0,
        },
        origin,
        extent: Extent {
            width: 32,
            height: 32,
        },
        clip: None,
        motion: Motion::Breathing {
            period: Duration::from_millis(1200),
            opacity: vec![1.0, 0.4, 1.0],
        },
        commands: dot(color),
    }
}

fn spinner() -> Lifted {
    Lifted {
        key: OverlayKey {
            index: 2,
            generation: 0,
        },
        origin: [120, 40],
        extent: Extent {
            width: 32,
            height: 32,
        },
        clip: Some([110, 30, 150, 60]),
        motion: Motion::Turning {
            period: Duration::from_millis(900),
            center: [16.0, 16.0],
        },
        commands: dot(srgb(30, 120, 220)),
    }
}

pub fn lifted_layers_follow_the_scene() {
    if !support::appkit() {
        return;
    }
    let Some(gpu) = RenderThread::start() else {
        return;
    };
    let window = support::window("metal overlay", (240.0, 160.0), (40, 80));
    let lease = window.layer_lease().expect("a live window");
    let scale = lease.geometry().scale;
    let watched = lease.clone();
    drive(LIMIT, move |_, _| match watched.geometry().covered {
        true => Flow::Wait(Duration::from_millis(10)),
        false => Flow::Done,
    });
    gpu.run(move |backend| {
        let mut host = Host {
            backend,
            lease: lease.clone(),
            generation: 0,
            renders: Vec::new(),
            destroyed: Vec::new(),
        };
        let mut overlay = Overlay::new(lease.layer(), 0, |surface| {
            panic!("the empty scene did not release surface {}", surface.0)
        });
        let red = srgb(225, 29, 72);
        overlay
            .compose(&mut host, vec![pulse([20, 20], red), spinner()], scale)
            .expect("the first layers compose");
        let states = overlay.states();
        assert_eq!(states.len(), 2, "{states:?}");
        assert_eq!(host.renders.len(), 2);
        for (surface, drawn, wanted) in &host.renders {
            assert!(
                drawn == wanted,
                "layer surface {} shows its commands",
                surface.0
            );
        }
        assert_eq!(overlay.animation_of(states[0].key), Some("opacity"));
        assert_eq!(
            overlay.animation_of(states[1].key),
            Some("transform.rotation.z")
        );
        assert!(states[1].masks && !states[0].masks);
        assert_eq!(states[0].content.width, 32.0 / scale);

        overlay
            .compose(&mut host, vec![pulse([20, 20], red), spinner()], scale)
            .expect("an unchanged scene composes");
        assert_eq!(host.renders.len(), 2, "an unchanged layer is not redrawn");

        overlay
            .compose(&mut host, vec![pulse([60, 24], red), spinner()], scale)
            .expect("a moved layer composes");
        assert_eq!(host.renders.len(), 2, "moving a layer does not redraw it");
        assert_eq!(overlay.states()[0].container.x, 60.0 / scale);

        overlay
            .compose(
                &mut host,
                vec![pulse([60, 24], srgb(250, 204, 21)), spinner()],
                scale,
            )
            .expect("a recoloured layer composes");
        assert_eq!(host.renders.len(), 3, "new commands redraw the layer once");
        let (_, drawn, wanted) = host.renders.last().expect("a render");
        assert!(drawn == wanted, "the redrawn layer shows its new commands");

        let spinner_surface = overlay.states()[1].surface;
        overlay
            .compose(&mut host, vec![pulse([60, 24], red)], scale)
            .expect("a removed layer composes");
        assert_eq!(overlay.states().len(), 1);
        assert_eq!(host.destroyed, vec![spinner_surface]);

        host.generation = 1;
        let before = overlay.states()[0].surface;
        overlay
            .compose(&mut host, vec![pulse([60, 24], red)], scale)
            .expect("layers rebuild after recovery");
        assert_ne!(
            overlay.states()[0].surface,
            before,
            "recovery rebuilds layers"
        );

        overlay
            .compose(&mut host, Vec::new(), scale)
            .expect("an empty scene composes");
        assert!(overlay.states().is_empty());
    });
    gpu.assert_clean();
}
