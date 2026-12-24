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
                    Some(bounds) => match plan.extent.pixel_region(plan.repaint_bounds(bounds)) {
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
    match retained {
        Retained::Stale => Some(extent.bounds()),
        Retained::Current => extent.damage_bounds(damage),
    }
}

fn full(extent: Extent) -> [u32; 4] {
    [0, 0, extent.width, extent.height]
}
