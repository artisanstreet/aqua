use aqua_graph::Extent;
use aqua_protocol::LogicalSize;

pub(super) const MIN_SCALE: f64 = 0.5;
pub(super) const MAX_SCALE: f64 = 4.0;
pub(super) const SOFTWARE_MAX_SCALE: f64 = 1.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Measurement {
    pub(super) css: LogicalSize,
    pub(super) ratio: f64,
    pub(super) pinch: f64,
    pub(super) device: Option<Extent>,
    pub(super) max_extent: u32,
    pub(super) max_scale: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Viewport {
    pub(super) logical: LogicalSize,
    pub(super) scale: f64,
    pub(super) physical: Extent,
}

fn positive(value: f64, fallback: f64) -> f64 {
    match value.is_finite() && value > 0.0 {
        true => value,
        false => fallback,
    }
}

impl Viewport {
    pub(super) fn fit(measurement: Measurement) -> Self {
        let width = positive(measurement.css.width, 1.0);
        let height = positive(measurement.css.height, 1.0);
        let ratio = positive(measurement.ratio, 1.0);
        let pinch = positive(measurement.pinch, 1.0).max(1.0);
        let limit = f64::from(measurement.max_extent.max(1));
        let max_scale = positive(measurement.max_scale, MAX_SCALE).clamp(MIN_SCALE, MAX_SCALE);
        let scale = (ratio * pinch)
            .clamp(MIN_SCALE, max_scale)
            .min(limit / width)
            .min(limit / height);
        let exact = measurement.device.filter(|device| {
            pinch == 1.0
                && scale == ratio
                && device.width > 0
                && device.height > 0
                && device.width <= measurement.max_extent
                && device.height <= measurement.max_extent
                && (f64::from(device.width) - width * scale).abs() < 1.0
                && (f64::from(device.height) - height * scale).abs() < 1.0
        });
        let physical = exact.unwrap_or_else(|| {
            Extent::new(
                (width * scale).round().max(1.0) as u32,
                (height * scale).round().max(1.0) as u32,
            )
        });
        Self {
            logical: LogicalSize::new(
                f64::from(physical.width) / scale,
                f64::from(physical.height) / scale,
            ),
            scale,
            physical,
        }
    }
}

pub(super) fn client_scale(display: LogicalSize, pixels: Extent) -> (f64, f64) {
    (
        display.width / f64::from(pixels.width.max(1)),
        display.height / f64::from(pixels.height.max(1)),
    )
}
