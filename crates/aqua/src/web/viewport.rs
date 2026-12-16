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
        let ratio = if ratio.is_finite() && ratio > 0.0 {
            ratio
        } else {
            1.0
        };
        let scale = match density {
            Density::Device => ratio.clamp(0.5, 4.0),
            Density::Logical => ratio.clamp(1.0, 2.0),
        };
        let physical = Extent::new(
            (logical.width * scale).round().max(1.0) as u32,
            (logical.height * scale).round().max(1.0) as u32,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logical_density_clamps_between_1x_and_2x() {
        let logical = LogicalSize::new(320.0, 480.0);

        let at_2x = Viewport::new(logical, 2.0, Density::Logical);
        assert_eq!(at_2x.scale, 2.0);
        assert_eq!(at_2x.physical, Extent::new(640, 960));

        let at_4x = Viewport::new(logical, 4.0, Density::Logical);
        assert_eq!(at_4x.scale, 2.0);
        assert_eq!(at_4x.physical, Extent::new(640, 960));

        let below_1x = Viewport::new(logical, 0.5, Density::Logical);
        assert_eq!(below_1x.scale, 1.0);
        assert_eq!(below_1x.physical, Extent::new(320, 480));
    }

    #[test]
    fn device_density_clamps_between_half_and_4x() {
        let logical = LogicalSize::new(320.0, 480.0);

        let low = Viewport::new(logical, 0.25, Density::Device);
        assert_eq!(low.scale, 0.5);
        assert_eq!(low.physical, Extent::new(160, 240));

        let high = Viewport::new(logical, 4.0, Density::Device);
        assert_eq!(high.scale, 4.0);
        assert_eq!(high.physical, Extent::new(1280, 1920));

        let capped = Viewport::new(logical, 6.0, Density::Device);
        assert_eq!(capped.scale, 4.0);
        assert_eq!(capped.physical, Extent::new(1280, 1920));

        let invalid = Viewport::new(logical, f64::NAN, Density::Logical);
        assert_eq!(invalid.scale, 1.0);
    }
}
