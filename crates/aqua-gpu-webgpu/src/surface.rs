use aqua_core::Rect;
use aqua_graph::{Extent, FramePlan};

use crate::image::Image;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Retained {
    Current,
    Stale,
}

pub struct Surface {
    pub image: Image,
    pub retained: Retained,
}

impl Surface {
    pub fn new(device: &wgpu::Device, extent: Extent, format: wgpu::TextureFormat) -> Self {
        Self {
            image: Image::new(device, extent, format),
            retained: Retained::Stale,
        }
    }
}

pub enum Unpresented {
    Nothing,
    InCanvas(wgpu::SurfaceTexture),
    InSurface,
}

#[derive(Clone, Copy, Debug)]
pub enum Paint<'a> {
    Everything,
    Damaged(&'a [Rect]),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Repaint {
    Everything,
    Region([u32; 4]),
    Nothing,
}

impl Repaint {
    pub fn plan(paint: Paint<'_>, retained: Retained, plan: &FramePlan) -> Self {
        match (paint, retained) {
            (Paint::Everything, _) | (Paint::Damaged(_), Retained::Stale) => Self::Everything,
            (Paint::Damaged(damage), Retained::Current) => {
                match damage.iter().copied().reduce(Rect::union) {
                    None => Self::Nothing,
                    Some(bounds) => match snap(plan.repaint_bounds(bounds), plan.extent) {
                        Some(region) if region == full(plan.extent) => Self::Everything,
                        Some(region) => Self::Region(region),
                        None => Self::Nothing,
                    },
                }
            }
        }
    }

    pub fn scissor(self) -> Option<[u32; 4]> {
        match self {
            Self::Region(region) => Some(region),
            Self::Everything | Self::Nothing => None,
        }
    }
}

pub fn bounds(damage: &[Rect], retained: Retained, extent: Extent) -> Option<Rect> {
    let region = match retained {
        Retained::Stale => Some(full(extent)),
        Retained::Current => damage
            .iter()
            .copied()
            .reduce(Rect::union)
            .and_then(|bounds| snap(bounds, extent)),
    };
    region.map(|[x, y, width, height]| Rect {
        x: x as f32,
        y: y as f32,
        w: width as f32,
        h: height as f32,
    })
}

fn full(extent: Extent) -> [u32; 4] {
    [0, 0, extent.width, extent.height]
}

fn snap(bounds: Rect, extent: Extent) -> Option<[u32; 4]> {
    let left = (bounds.x.floor().max(0.0) as u32).min(extent.width);
    let top = (bounds.y.floor().max(0.0) as u32).min(extent.height);
    let right = (bounds.right().ceil().max(0.0) as u32).min(extent.width);
    let bottom = (bounds.bottom().ceil().max(0.0) as u32).min(extent.height);
    (right > left && bottom > top).then(|| [left, top, right - left, bottom - top])
}
