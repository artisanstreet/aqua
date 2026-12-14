use std::sync::{Arc, Mutex};

use aqua_core::Oklch;
use aqua_gpu_ref::{raster::to_straight_rgba8, RefBackend};
use aqua_graph::{plan_paint, Extent};
use aqua_protocol::{FrameInputs, GpuBackend, GpuError, PresentHint};

#[test]
fn a_resized_canvas_only_presents_new_pixels_in_straight_alpha() {
    let mut gpu = RefBackend::new();
    let portrait = Extent::new(1, 2);
    let landscape = Extent::new(2, 1);
    let frames = Arc::new(Mutex::new(Vec::new()));
    let output = Arc::clone(&frames);
    let surface = gpu
        .create_presented_surface(portrait, move |layer| {
            output
                .lock()
                .unwrap()
                .push((layer.width, layer.height, to_straight_rgba8(layer)));
            Ok(())
        })
        .unwrap();
    let frame = FrameInputs { surface };
    let red = Oklch::from_srgb8(255, 0, 0, 0.5);
    gpu.execute(&plan_paint(portrait, red, &[]).unwrap(), &frame)
        .unwrap();
    gpu.present(surface, PresentHint::Immediate).unwrap();
    gpu.resize_surface(surface, landscape).unwrap();
    assert!(matches!(
        gpu.present(surface, PresentHint::Immediate),
        Err(GpuError::DeviceFailure(_))
    ));
    let empty = plan_paint(landscape, Oklch::TRANSPARENT, &[]).unwrap();
    gpu.execute(&empty, &frame).unwrap();
    gpu.present(surface, PresentHint::Immediate).unwrap();
    gpu.destroy_surface(surface).unwrap();
    assert!(matches!(
        gpu.present(surface, PresentHint::Immediate),
        Err(GpuError::UnknownSurface(id)) if id == surface
    ));
    assert_eq!(
        *frames.lock().unwrap(),
        [(1, 2, [255, 0, 0, 128].repeat(2)), (2, 1, vec![0; 8])]
    );
}
