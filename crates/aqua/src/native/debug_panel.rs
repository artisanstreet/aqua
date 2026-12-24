use aqua_core::Size;
use aqua_graph::Extent;
use aqua_protocol::AquaWindowId;
use aqua_shell::{ShellEvent, WindowOptions as ShellOptions};

use super::gpu;
use super::platform::shell::Window;
use crate::debug::panel::SURFACE;
use crate::debug::window::hosted::PanelWindow;
use crate::debug::window::{View, HEIGHT, TITLE, WIDTH};
use crate::runtime::Aqua;

pub(super) struct DebugPanel {
    window: Window,
    panel: PanelWindow,
}

pub(super) enum Routed {
    Elsewhere,
    Handled,
    Closed,
}

fn logical(window: Window) -> (Size, f32) {
    let scale = window.scale();
    let (width, height) = window.inner_size();
    (
        Size {
            w: (f64::from(width) / scale) as f32,
            h: (f64::from(height) / scale) as f32,
        },
        scale as f32,
    )
}

fn physical(window: Window) -> Extent {
    let (width, height) = window.inner_size();
    Extent {
        width: width.max(1),
        height: height.max(1),
    }
}

#[cfg(target_os = "linux")]
fn factory(window: Window, aqua: &Aqua) -> Result<crate::render::link::InitFactory, String> {
    let lease = window
        .surface_lease()
        .ok_or("the debug panel window has no surface to render into")?;
    Ok(gpu::factory(
        window.id(),
        lease,
        physical(window),
        aqua.fonts().clone(),
        aqua.runs().clone(),
        SURFACE,
    ))
}

#[cfg(target_os = "macos")]
fn factory(window: Window, aqua: &Aqua) -> Result<crate::render::link::InitFactory, String> {
    let lease = window
        .layer_lease()
        .ok_or("the debug panel window has no layer to render into")?;
    Ok(gpu::factory(
        window.id(),
        lease,
        physical(window),
        aqua.fonts().clone(),
        aqua.runs().clone(),
        SURFACE,
    ))
}

impl DebugPanel {
    pub(super) fn open(aqua: &Aqua) -> Result<DebugPanel, String> {
        let window = Window::create(&ShellOptions {
            title: TITLE.into(),
            logical_size: (f64::from(WIDTH), f64::from(HEIGHT)),
            dark: true,
            app_id: aqua.config().app_id.clone(),
            ..ShellOptions::default()
        })
        .map_err(|error| error.to_string())?;
        if let Err(error) = window.show() {
            window.destroy();
            return Err(error.to_string());
        }
        crate::debug::panel_window(window.id().raw() as isize);
        let factory = match factory(window, aqua) {
            Ok(factory) => factory,
            Err(error) => {
                window.destroy();
                return Err(error);
            }
        };
        let (size, scale) = logical(window);
        let view = View {
            size,
            scale,
            ..View::default()
        };
        match PanelWindow::spawn(factory, view, aqua.fonts().clone(), aqua.runs().clone()) {
            Ok(panel) => Ok(DebugPanel { window, panel }),
            Err(error) => {
                window.destroy();
                Err(error.to_string())
            }
        }
    }

    pub(super) fn route(&self, id: AquaWindowId, event: &ShellEvent) -> Routed {
        if id != self.window.id() {
            return Routed::Elsewhere;
        }
        match event {
            ShellEvent::Resized { .. } | ShellEvent::ScaleChanged { .. } => {
                let (size, scale) = logical(self.window);
                self.panel.resize(size, scale);
                Routed::Handled
            }
            ShellEvent::CloseRequested | ShellEvent::Destroyed => Routed::Closed,
            _ => Routed::Handled,
        }
    }

    pub(super) fn observe(&self, watched: Option<(Window, Size)>) {
        let refresh = watched
            .and_then(|(window, _)| window.refresh_interval())
            .and_then(|interval| u64::try_from(interval.as_nanos()).ok())
            .filter(|nanos| *nanos > 0);
        let observed = watched.map(|(_, size)| size).unwrap_or_default();
        self.panel.observe(refresh, observed);
    }

    pub(super) fn running(&self) -> bool {
        self.panel.running()
    }

    pub(super) fn close(self) {
        self.panel.close();
        self.window.destroy();
    }
}
