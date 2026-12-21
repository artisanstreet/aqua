#![cfg(target_vendor = "apple")]

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use aqua_gpu_metal::window::overlay::{
    ContentLayer, Lifted, Motion, Overlay, OverlayHost, OverlayKey,
};
use aqua_graph::{Extent, PaintCommand};
use aqua_protocol::{GpuError, SurfaceId};
use objc2_quartz_core::CAMetalLayer;

struct Host {
    created: u32,
    released: Rc<RefCell<Vec<SurfaceId>>>,
}

impl OverlayHost for Host {
    fn generation(&self) -> u32 {
        0
    }

    fn create_surface(&mut self, _: ContentLayer, _: Extent) -> Result<SurfaceId, GpuError> {
        self.created += 1;
        Ok(SurfaceId(self.created))
    }

    fn render(
        &mut self,
        surface: SurfaceId,
        _: Extent,
        _: &[PaintCommand],
    ) -> Result<(), GpuError> {
        match surface {
            SurfaceId(2) => Err(GpuError::Unsupported("no drawable")),
            _ => Ok(()),
        }
    }

    fn destroy_surface(&mut self, surface: SurfaceId) -> Result<(), GpuError> {
        self.released.borrow_mut().push(surface);
        Ok(())
    }
}

fn spinner(index: u32) -> Lifted {
    Lifted {
        key: OverlayKey {
            index,
            generation: 0,
        },
        origin: [0, 0],
        extent: Extent::new(32, 32),
        clip: None,
        motion: Motion::Turning {
            period: Duration::from_secs(1),
            center: [16.0, 16.0],
        },
        commands: Vec::new(),
    }
}

#[test]
fn falling_back_to_frame_rendering_releases_both_failed_and_visible_layers() {
    let released = Rc::new(RefCell::new(Vec::new()));
    let mut host = Host {
        created: 0,
        released: released.clone(),
    };
    let mut overlay = Overlay::new(CAMetalLayer::new(), 0, move |surface| {
        released.borrow_mut().push(surface);
    });
    let result = overlay.compose(&mut host, vec![spinner(1), spinner(2)], 1.0);
    assert_eq!(result, Err(GpuError::Unsupported("no drawable")));
    assert_eq!(*host.released.borrow(), [SurfaceId(2)]);
    drop(overlay);
    assert_eq!(*host.released.borrow(), [SurfaceId(2), SurfaceId(1)]);
}
