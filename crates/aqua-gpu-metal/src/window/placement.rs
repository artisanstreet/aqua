use aqua_graph::Extent;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Down,
    Up,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub container: Frame,
    pub masks: bool,
    pub content: Frame,
    pub anchor: [f64; 2],
    pub turn: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Request {
    pub origin: [i32; 2],
    pub extent: Extent,
    pub clip: Option<[i32; 4]>,
    pub pivot: Option<[f32; 2]>,
    pub scale: f64,
    pub parent_height: f64,
    pub axis: Axis,
}

fn vertical(top: f64, height: f64, span: f64, axis: Axis) -> f64 {
    match axis {
        Axis::Down => top,
        Axis::Up => span - top - height,
    }
}

pub fn place(request: Request) -> Placement {
    let Request {
        origin,
        extent,
        clip,
        pivot,
        scale,
        parent_height,
        axis,
    } = request;
    let points = |pixels: i32| f64::from(pixels) / scale;
    let (width, height) = (
        f64::from(extent.width) / scale,
        f64::from(extent.height) / scale,
    );
    let (left, top, right, bottom) = match clip {
        Some([left, top, right, bottom]) => (left, top, right.max(left), bottom.max(top)),
        None => (
            origin[0],
            origin[1],
            origin[0] + extent.width as i32,
            origin[1] + extent.height as i32,
        ),
    };
    let container_height = points(bottom - top);
    let container = Frame {
        x: points(left),
        y: vertical(points(top), container_height, parent_height, axis),
        width: points(right - left),
        height: container_height,
    };
    let content = Frame {
        x: points(origin[0] - left),
        y: vertical(points(origin[1] - top), height, container_height, axis),
        width,
        height,
    };
    let anchor = match (pivot, extent.width, extent.height) {
        (Some([x, y]), w, h) if w > 0 && h > 0 => {
            let along = f64::from(y) / f64::from(h);
            [
                f64::from(x) / f64::from(w),
                match axis {
                    Axis::Down => along,
                    Axis::Up => 1.0 - along,
                },
            ]
        }
        _ => [0.5, 0.5],
    };
    Placement {
        container,
        masks: clip.is_some(),
        content,
        anchor,
        turn: match axis {
            Axis::Down => std::f64::consts::TAU,
            Axis::Up => -std::f64::consts::TAU,
        },
    }
}
