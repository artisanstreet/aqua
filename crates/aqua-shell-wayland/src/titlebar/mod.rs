mod layout;
mod paint;

pub(crate) use layout::{Controls, HEIGHT};

use crate::chrome::Hit;
use crate::decoration::{Frame, Style};
use crate::state::{Shell, WindowState};
use crate::toplevel::Role;
use crate::{TitleMask, TitleRaster};
use aqua_protocol::{CaptionControl, WindowId};
use paint::Look;
use rustix::fs::{memfd_create, MemfdFlags};
use std::fs::File;
use std::os::fd::AsFd;
use std::os::unix::fs::FileExt;
use std::rc::Rc;
use wayland_client::protocol::wl_shm::Format;
use wayland_client::protocol::wl_subcompositor::WlSubcompositor;
use wayland_client::protocol::wl_subsurface::WlSubsurface;
use wayland_client::protocol::wl_surface::{self, WlSurface};
use wayland_client::{delegate_noop, Connection, Dispatch, QueueHandle};
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Decoration(pub WindowId);

#[derive(Debug, thiserror::Error)]
pub(crate) enum PaintError {
    #[error("window {window:?}: creating the title bar buffer: {source}")]
    Memfd {
        window: WindowId,
        source: std::io::Error,
    },
    #[error("window {window:?}: the title bar is {width}x{height} pixels, too large for wl_shm")]
    Oversized {
        window: WindowId,
        width: u32,
        height: u32,
    },
}

struct Painted {
    look: Look,
    title: String,
}

struct CachedTitle {
    title: String,
    size: u32,
    width: u32,
    mask: Option<TitleMask>,
}

pub(crate) struct Titlebar {
    surface: WlSurface,
    subsurface: WlSubsurface,
    viewport: Option<WpViewport>,
    pub hover: Option<CaptionControl>,
    pub pressed: Option<CaptionControl>,
    painted: Option<Painted>,
    cached: Option<CachedTitle>,
    shown: bool,
}

impl Drop for Titlebar {
    fn drop(&mut self) {
        if let Some(viewport) = self.viewport.take() {
            viewport.destroy();
        }
        self.subsurface.destroy();
        self.surface.destroy();
    }
}

impl Titlebar {
    fn new(shell: &Shell, subcompositor: &WlSubcompositor, window: &WindowState) -> Titlebar {
        let qh = &shell.qh;
        let compositor = shell
            .globals
            .compositor
            .as_ref()
            .expect("invariant: connect refuses compositors without wl_compositor");
        let surface = compositor.create_surface(qh, Decoration(window.id));
        let subsurface = subcompositor.get_subsurface(&surface, &window.core.surface, qh, ());
        subsurface.set_position(0, -(HEIGHT as i32));
        subsurface.set_desync();
        let viewport = shell
            .globals
            .viewporter
            .as_ref()
            .map(|viewporter| viewporter.get_viewport(&surface, qh, ()));
        Titlebar {
            surface,
            subsurface,
            viewport,
            hover: None,
            pressed: None,
            painted: None,
            cached: None,
            shown: false,
        }
    }

    fn title_mask(
        &mut self,
        raster: Option<&Rc<dyn TitleRaster>>,
        title: &str,
        look: &Look,
    ) -> Option<&TitleMask> {
        let size = paint::title_size(look.scale);
        let width = paint::title_width(look);
        let fresh = self.cached.as_ref().is_some_and(|cached| {
            cached.title == title && cached.size == size.to_bits() && cached.width == width
        });
        if !fresh {
            self.cached = Some(CachedTitle {
                title: title.to_owned(),
                size: size.to_bits(),
                width,
                mask: raster.and_then(|raster| raster.raster(title, size, width)),
            });
        }
        self.cached.as_ref().and_then(|cached| cached.mask.as_ref())
    }
}

fn controls(window: &WindowState) -> Controls {
    let offered = window
        .role
        .toplevel()
        .and_then(|toplevel| toplevel.capabilities);
    Controls {
        minimize: window.spec.minimizable && offered.is_none_or(|offered| offered.minimize),
        maximize: window.spec.maximizable
            && window.spec.resizable
            && offered.is_none_or(|offered| offered.maximize),
        close: window.spec.closable,
    }
}

pub(crate) fn visible(window: &WindowState) -> bool {
    window.frame.style() == Style::Drawn && !window.states.fullscreen
}

pub(crate) fn extra_height(window: &WindowState) -> i32 {
    match visible(window) {
        true => HEIGHT as i32,
        false => 0,
    }
}

pub(crate) fn hit(window: &WindowState, at: (f64, f64)) -> Hit {
    layout::hit(
        at,
        f64::from(window.logical.0),
        controls(window),
        window.spec.resizable && !window.states.constrained(),
    )
}

fn look(window: &WindowState, titlebar: &Titlebar) -> Look {
    Look {
        width: f64::from(window.logical.0.max(1)),
        scale: window.scale.value,
        dark: window.spec.dark,
        active: window.states.activated,
        maximized: window.states.maximized,
        rounded: !window.states.constrained(),
        controls: controls(window),
        hover: titlebar.hover,
        pressed: titlebar.pressed,
    }
}

fn upload(
    shell: &Shell,
    id: WindowId,
    canvas: &paint::Canvas,
) -> Result<wayland_client::protocol::wl_buffer::WlBuffer, PaintError> {
    let oversized = || PaintError::Oversized {
        window: id,
        width: canvas.width,
        height: canvas.height,
    };
    let width = i32::try_from(canvas.width).map_err(|_| oversized())?;
    let height = i32::try_from(canvas.height).map_err(|_| oversized())?;
    let stride = width.checked_mul(4).ok_or_else(oversized)?;
    let length = stride.checked_mul(height).ok_or_else(oversized)?;
    let memfd = |source: std::io::Error| PaintError::Memfd { window: id, source };
    let file = File::from(
        memfd_create("aqua-titlebar", MemfdFlags::CLOEXEC)
            .map_err(|errno| memfd(std::io::Error::from(errno)))?,
    );
    file.write_all_at(&canvas.bgra, 0).map_err(memfd)?;
    let shm = shell
        .globals
        .shm
        .as_ref()
        .expect("invariant: connect refuses compositors without wl_shm");
    let pool = shm.create_pool(file.as_fd(), length, &shell.qh, ());
    let buffer = pool.create_buffer(0, width, height, stride, Format::Argb8888, &shell.qh, ());
    pool.destroy();
    Ok(buffer)
}

fn hide(titlebar: &mut Titlebar) {
    if titlebar.shown {
        titlebar.surface.attach(None, 0, 0);
        titlebar.surface.commit();
        titlebar.shown = false;
        titlebar.painted = None;
    }
}

fn present(shell: &mut Shell, id: WindowId) -> Result<(), PaintError> {
    let raster = shell
        .windows
        .get(&id)
        .and_then(|window| window.title_raster.clone());
    let Some(window) = shell.windows.get_mut(&id) else {
        return Ok(());
    };
    let show = visible(window) && matches!(window.role, Role::Mapped(_));
    let title = window.spec.title.clone();
    let integer_scale = match crate::scale::scaling(window) {
        crate::scale::Scaling::Viewport => None,
        crate::scale::Scaling::BufferScale(factor) => Some(factor),
    };
    let next = {
        let Frame::Drawn(titlebar) = &window.frame else {
            return Ok(());
        };
        look(window, titlebar)
    };
    let Frame::Drawn(titlebar) = &mut window.frame else {
        return Ok(());
    };
    if !show {
        hide(titlebar);
        return Ok(());
    }
    let current = titlebar
        .painted
        .as_ref()
        .is_some_and(|painted| painted.look == next && painted.title == title);
    if current {
        return Ok(());
    }
    let canvas = {
        let mask = titlebar.title_mask(raster.as_ref(), &title, &next);
        paint::paint(&next, mask)
    };
    let surface = titlebar.surface.clone();
    let viewport = titlebar.viewport.clone();
    let buffer = upload(shell, id, &canvas)?;
    surface.attach(Some(&buffer), 0, 0);
    match (viewport, integer_scale) {
        (Some(viewport), _) => {
            viewport.set_destination(next.width.round() as i32, HEIGHT as i32);
            surface.set_buffer_scale(1);
        }
        (None, factor) => surface.set_buffer_scale(factor.unwrap_or(1)),
    }
    surface.damage_buffer(0, 0, canvas.width as i32, canvas.height as i32);
    surface.commit();
    if let Some(titlebar) = shell
        .windows
        .get_mut(&id)
        .and_then(|window| window.frame.titlebar_mut())
    {
        titlebar.shown = true;
        titlebar.painted = Some(Painted { look: next, title });
    }
    Ok(())
}

pub(crate) fn refresh(shell: &mut Shell, id: WindowId) {
    if let Err(error) = present(shell, id) {
        eprintln!("aqua: {error}");
    }
}

pub(crate) fn geometry(window: &WindowState) {
    let Some(toplevel) = window.role.toplevel() else {
        return;
    };
    if window.frame.style() != Style::Drawn {
        return;
    }
    let extra = extra_height(window);
    toplevel.xdg_surface.set_window_geometry(
        0,
        -extra,
        window.logical.0.max(1),
        window.logical.1.max(1) + extra,
    );
}

pub(crate) fn adopt(shell: &mut Shell, id: WindowId, style: Style) {
    let subcompositor = shell.globals.subcompositor.clone();
    let Some(window) = shell.windows.get(&id) else {
        return;
    };
    if window.frame.style() == style {
        return;
    }
    let frame = match (style, subcompositor) {
        (Style::Drawn, Some(subcompositor)) => {
            Frame::Drawn(Box::new(Titlebar::new(shell, &subcompositor, window)))
        }
        (Style::Drawn, None) => Frame::Band,
        (Style::Server, _) => Frame::Server,
        (Style::Band, _) => Frame::Band,
        (Style::App, _) => Frame::App,
    };
    if let Some(window) = shell.windows.get_mut(&id) {
        window.frame = frame;
        crate::toplevel::apply_limits(window);
    }
}

pub(crate) fn set_hover(shell: &mut Shell, id: WindowId, hover: Option<CaptionControl>) {
    let changed = shell
        .windows
        .get_mut(&id)
        .and_then(|window| window.frame.titlebar_mut())
        .is_some_and(|titlebar| std::mem::replace(&mut titlebar.hover, hover) != hover);
    if changed {
        refresh(shell, id);
    }
}

pub(crate) fn set_pressed(shell: &mut Shell, id: WindowId, pressed: Option<CaptionControl>) {
    let changed = shell
        .windows
        .get_mut(&id)
        .and_then(|window| window.frame.titlebar_mut())
        .is_some_and(|titlebar| std::mem::replace(&mut titlebar.pressed, pressed) != pressed);
    if changed {
        refresh(shell, id);
    }
}

impl Dispatch<WlSurface, Decoration> for Shell {
    fn event(
        _: &mut Self,
        _: &WlSurface,
        _: wl_surface::Event,
        _: &Decoration,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(Shell: WlSubcompositor);
delegate_noop!(Shell: WlSubsurface);
