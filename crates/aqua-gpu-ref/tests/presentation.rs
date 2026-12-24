use std::sync::{Arc, Mutex};

use aqua_core::Oklch;
use aqua_gpu_ref::{
    raster::{to_straight_rgba8, to_straight_rgba8_region, Layer},
    RefBackend,
};
use aqua_graph::{plan_paint, Extent};
use aqua_protocol::{FrameInputs, GpuBackend, GpuError, PresentHint, TextureRegion};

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

#[test]
fn a_canvas_patch_uses_the_surface_stride_and_keeps_straight_alpha() {
    let mut layer = Layer::filled(5, 4, [0.0, 0.0, 1.0, 1.0]);
    layer.put(2, 1, [0.5, 0.0, 0.0, 0.5]);
    layer.put(3, 1, [0.0, 0.25, 0.0, 0.25]);
    layer.put(2, 2, [0.25, 0.25, 0.5, 0.5]);
    layer.put(3, 2, [0.0; 4]);
    let region = TextureRegion {
        x: 2,
        y: 1,
        extent: Extent::new(2, 2),
    };
    assert_eq!(
        to_straight_rgba8_region(&layer, region).unwrap(),
        [255, 0, 0, 128, 0, 255, 0, 64, 128, 128, 255, 128, 0, 0, 0, 0],
    );
    for (x, y) in [(4, 1), (1, 3), (u32::MAX, 0)] {
        assert!(matches!(
            to_straight_rgba8_region(&layer, TextureRegion { x, y, ..region }),
            Err(GpuError::DeviceFailure(_))
        ));
    }
}
