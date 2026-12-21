use crate::chrome::Hit;
use aqua_protocol::CaptionControl;
use wayland_protocols::xdg::shell::client::xdg_toplevel::ResizeEdge;

pub(crate) const HEIGHT: f64 = 38.0;
pub(crate) const EDGE: f64 = 5.0;
pub(crate) const RADIUS: f64 = 10.0;
pub(crate) const BUTTON: f64 = 24.0;
const PITCH: f64 = 34.0;
const MARGIN: f64 = 7.0;
const TITLE_GAP: f64 = 12.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Controls {
    pub minimize: bool,
    pub maximize: bool,
    pub close: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Button {
    pub control: CaptionControl,
    pub center: (f64, f64),
}

impl Button {
    fn slot(self) -> (f64, f64) {
        (self.center.0 - PITCH / 2.0, self.center.0 + PITCH / 2.0)
    }
}

pub(crate) fn buttons(width: f64, controls: Controls) -> Vec<Button> {
    [
        (CaptionControl::Close, controls.close),
        (CaptionControl::Maximize, controls.maximize),
        (CaptionControl::Minimize, controls.minimize),
    ]
    .into_iter()
    .filter(|(_, shown)| *shown)
    .enumerate()
    .map(|(index, (control, _))| Button {
        control,
        center: (
            width - MARGIN - PITCH / 2.0 - PITCH * index as f64,
            HEIGHT / 2.0,
        ),
    })
    .collect()
}

pub(crate) fn title_span(width: f64, controls: Controls) -> (f64, f64) {
    let reserved = buttons(width, controls)
        .last()
        .map_or(MARGIN, |button| width - button.slot().0)
        + TITLE_GAP;
    (
        reserved.min(width / 2.0),
        (width - reserved).max(width / 2.0),
    )
}

fn edge(at: (f64, f64), width: f64) -> Option<ResizeEdge> {
    let corner = RADIUS + EDGE;
    let (left, right, top) = (at.0 < EDGE, at.0 >= width - EDGE, at.1 < EDGE);
    match (top, left, right) {
        (true, _, _) if at.0 < corner => Some(ResizeEdge::TopLeft),
        (true, _, _) if at.0 >= width - corner => Some(ResizeEdge::TopRight),
        (true, _, _) => Some(ResizeEdge::Top),
        (false, true, _) if at.1 < corner => Some(ResizeEdge::TopLeft),
        (false, _, true) if at.1 < corner => Some(ResizeEdge::TopRight),
        (false, true, _) => Some(ResizeEdge::Left),
        (false, _, true) => Some(ResizeEdge::Right),
        (false, false, false) => None,
    }
}

pub(crate) fn hit(at: (f64, f64), width: f64, controls: Controls, resizable: bool) -> Hit {
    let resize = resizable.then(|| edge(at, width)).flatten();
    let control = || {
        buttons(width, controls)
            .into_iter()
            .find(|button| {
                let (left, right) = button.slot();
                at.0 >= left && at.0 < right && at.1 >= 0.0 && at.1 < HEIGHT
            })
            .map(|button| button.control)
    };
    match (resize, control()) {
        (Some(edge), _) => Hit::Edge(edge),
        (None, Some(control)) => Hit::Control(control),
        (None, None) => Hit::Caption,
    }
}
