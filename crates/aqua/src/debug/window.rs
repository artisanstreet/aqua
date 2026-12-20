use std::sync::Arc;
use std::time::Duration;
use web_time::Instant;

use aqua_core::Size;
use aqua_protocol::{RenderCommand, RenderInput};
use aqua_runtime::RenderSide;
use aqua_text::{SharedFonts, SharedRuns};

use super::panel::Panel;
use crate::render::host::{FrameTarget, RenderStats};

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod hosted;
#[cfg(windows)]
pub mod win32;

#[cfg(windows)]
pub use win32::open;

pub const WIDTH: u32 = 480;
pub const HEIGHT: u32 = 960;
pub const TITLE: &str = "Aqua Debug";
const TICK: Duration = Duration::from_millis(33);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct View {
    pub size: Size,
    pub scale: f32,
    pub refresh: Option<u64>,
    pub observed: Size,
}

pub fn drive(
    mut target: Box<dyn FrameTarget>,
    fonts: SharedFonts,
    runs: SharedRuns,
    mut next: impl FnMut() -> Option<View>,
) {
    let idle = Arc::new(RenderStats::default());
    let mut side = RenderSide::new();
    let mut panel = Panel::new(fonts, runs);
    let mut frame = 0;
    while let Some(view) = next() {
        let started = Instant::now();
        side.step(RenderInput {
            commands: vec![RenderCommand::Viewport {
                size: view.size,
                scale: view.scale,
            }],
            feedback: Vec::new(),
            present_at: aqua_protocol::Instant::from_nanos(0),
        });
        let watched = super::watched();
        let stats = watched.as_ref().map_or(&idle, |watched| &watched.stats);
        side.set_overlay(panel.items(view.size, stats, view.refresh, view.observed));
        frame += 1;
        target.wait_frame();
        target.present(&mut side, frame);
        std::thread::sleep(TICK.saturating_sub(started.elapsed()));
    }
}
