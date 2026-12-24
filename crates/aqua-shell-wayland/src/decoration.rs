use crate::state::Spec;
use crate::titlebar::Titlebar;
use aqua_shell::{Chrome, WindowKind};
use wayland_protocols::xdg::decoration::zv1::client::zxdg_toplevel_decoration_v1::Mode;

pub(crate) const NATIVE_FALLBACK_BAND: f64 = 40.0;

pub(crate) enum Frame {
    Server,
    Drawn(Box<Titlebar>),
    Band,
    App,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Style {
    Server,
    Drawn,
    Band,
    App,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Negotiation {
    Pending,
    Unavailable,
    Granted(Mode),
}

impl Frame {
    pub(crate) fn style(&self) -> Style {
        match self {
            Frame::Server => Style::Server,
            Frame::Drawn(_) => Style::Drawn,
            Frame::Band => Style::Band,
            Frame::App => Style::App,
        }
    }

    pub(crate) fn titlebar_mut(&mut self) -> Option<&mut Titlebar> {
        match self {
            Frame::Drawn(titlebar) => Some(titlebar),
            _ => None,
        }
    }
}

pub(crate) fn requested(spec: &Spec) -> Mode {
    match (spec.kind, spec.chrome) {
        (WindowKind::Normal, Chrome::Native) => Mode::ServerSide,
        _ => Mode::ClientSide,
    }
}

pub(crate) fn style(spec: &Spec, negotiation: Negotiation, subsurfaces: bool) -> Style {
    match (spec.kind, spec.chrome, negotiation, subsurfaces) {
        (WindowKind::Normal, Chrome::Native, Negotiation::Pending, _)
        | (WindowKind::Normal, Chrome::Native, Negotiation::Granted(Mode::ServerSide), _) => {
            Style::Server
        }
        (WindowKind::Normal, Chrome::Native, _, true) => Style::Drawn,
        (WindowKind::Normal, Chrome::Native, _, false) => Style::Band,
        _ => Style::App,
    }
}
