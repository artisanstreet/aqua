use aqua_graph::Extent;
use aqua_protocol::LogicalSize;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Density {
    Device,
    Logical,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Viewport {
    pub(super) logical: LogicalSize,
    pub(super) scale: f64,
    pub(super) physical: Extent,
    pub(super) density: Density,
}

impl Viewport {
    pub(super) fn new(logical: LogicalSize, ratio: f64, density: Density) -> Self {
        let scale = match density {
            Density::Device => ratio.max(1.0),
            Density::Logical => 1.0,
        };
        let physical = Extent::new(
            (logical.width * scale).round() as u32,
            (logical.height * scale).round() as u32,
        );
        Self {
            logical,
            physical,
            density,
            scale,
        }
    }
}

pub(super) fn client_scale(display: LogicalSize, pixels: Extent) -> (f64, f64) {
    (
        display.width / f64::from(pixels.width.max(1)),
        display.height / f64::from(pixels.height.max(1)),
    )
}
