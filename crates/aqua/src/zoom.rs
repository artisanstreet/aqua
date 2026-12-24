use aqua_core::{InputEvent, Point, PointerDetail, PointerEvent, Reading, Rect};
use aqua_protocol::chrome::{CaptionRegion, DragRegions};
use aqua_protocol::ime::{ImeDocument, ImeGeometry, ImeLine, ImeStop};
use aqua_protocol::{ImeCommand, LogicalSize, WindowEvent};

use crate::runtime::ExternalFileDrag;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zoom(f64);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NativeChrome {
    pub min_size: Option<LogicalSize>,
    pub max_size: Option<LogicalSize>,
}

impl Zoom {
    pub const ACTUAL: Self = Self(1.0);

    #[must_use]
    pub fn new(factor: f64) -> Option<Self> {
        (factor.is_finite() && factor > 0.0).then_some(Self(factor))
    }

    #[must_use]
    pub fn factor(self) -> f64 {
        self.0
    }

    fn narrow(self) -> f32 {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "zoom factors are small positive ratios"
        )]
        let narrow = self.0 as f32;
        narrow
    }

    #[must_use]
    pub fn inward_size(self, size: LogicalSize) -> LogicalSize {
        LogicalSize::new(size.width / self.0, size.height / self.0)
    }

    #[must_use]
    pub fn outward_size(self, size: LogicalSize) -> LogicalSize {
        LogicalSize::new(size.width * self.0, size.height * self.0)
    }

    #[must_use]
    pub fn chrome(self, chrome: NativeChrome) -> NativeChrome {
        NativeChrome {
            min_size: chrome.min_size.map(|size| self.outward_size(size)),
            max_size: chrome.max_size.map(|size| self.outward_size(size)),
        }
    }

    #[must_use]
    pub fn inward_point(self, point: Point) -> Point {
        let factor = self.narrow();
        Point::new(point.x / factor, point.y / factor)
    }

    #[must_use]
    pub fn outward_point(self, point: Point) -> Point {
        let factor = self.narrow();
        Point::new(point.x * factor, point.y * factor)
    }

    #[must_use]
    pub fn window_event(self, event: &WindowEvent) -> WindowEvent {
        match event {
            WindowEvent::Resized(id, size) => WindowEvent::Resized(*id, self.inward_size(*size)),
            WindowEvent::ScaleChanged(id, scale) => WindowEvent::ScaleChanged(*id, scale * self.0),
            WindowEvent::InsetsChanged(id, insets) => {
                WindowEvent::InsetsChanged(*id, insets.scaled(1.0 / self.0))
            }
            WindowEvent::PostureChanged(id, posture) => {
                WindowEvent::PostureChanged(*id, posture.scaled(1.0 / self.0))
            }
            WindowEvent::CloseRequested(_)
            | WindowEvent::Focused(..)
            | WindowEvent::Occluded(..)
            | WindowEvent::Fullscreen(..)
            | WindowEvent::ThemeChanged(..)
            | WindowEvent::PreferencesChanged(..)
            | WindowEvent::DisplayChanged(..)
            | WindowEvent::RedrawRequested(_)
            | WindowEvent::Destroyed(_) => event.clone(),
        }
    }

    fn pointer(self, pointer: &PointerEvent) -> PointerEvent {
        let shrink = 1.0 / self.narrow();
        PointerEvent {
            position: self.inward_point(pointer.position),
            detail: PointerDetail {
                contact_size: match pointer.detail.contact_size {
                    Reading::Reported(size) => size.scaled(shrink).into(),
                    Reading::NotReported => Reading::NotReported,
                },
                ..pointer.detail
            },
            ..*pointer
        }
    }

    #[must_use]
    pub fn input(self, event: &InputEvent) -> InputEvent {
        match event {
            InputEvent::PointerMove(pointer) => InputEvent::PointerMove(self.pointer(pointer)),
            InputEvent::PointerDown(pointer, button) => {
                InputEvent::PointerDown(self.pointer(pointer), *button)
            }
            InputEvent::PointerUp(pointer, button) => {
                InputEvent::PointerUp(self.pointer(pointer), *button)
            }
            InputEvent::Scroll {
                at,
                delta,
                phase,
                source,
            } => InputEvent::Scroll {
                at: self.inward_point(*at),
                delta: *delta,
                phase: *phase,
                source: *source,
            },
            InputEvent::Gesture { at, phase, gesture } => InputEvent::Gesture {
                at: self.inward_point(*at),
                phase: *phase,
                gesture: *gesture,
            },
            InputEvent::PointerCancel { .. }
            | InputEvent::PointerLeft
            | InputEvent::KeyDown(_)
            | InputEvent::KeyUp(_)
            | InputEvent::ModifiersChanged(_)
            | InputEvent::TextInput { .. }
            | InputEvent::Ime(_)
            | InputEvent::ImeReplace { .. }
            | InputEvent::ImeSelect { .. }
            | InputEvent::Focused(_) => event.clone(),
        }
    }

    #[must_use]
    pub fn file_drag(self, drag: &ExternalFileDrag) -> ExternalFileDrag {
        match drag {
            ExternalFileDrag::Enter { paths, position } => ExternalFileDrag::Enter {
                paths: paths.clone(),
                position: self.inward_point(*position),
            },
            ExternalFileDrag::Move { position } => ExternalFileDrag::Move {
                position: self.inward_point(*position),
            },
            ExternalFileDrag::Submit { position } => ExternalFileDrag::Submit {
                position: self.inward_point(*position),
            },
            ExternalFileDrag::Exit => ExternalFileDrag::Exit,
        }
    }

    fn outward_box(self, (x0, y0, x1, y1): (f64, f64, f64, f64)) -> (f64, f64, f64, f64) {
        (x0 * self.0, y0 * self.0, x1 * self.0, y1 * self.0)
    }

    #[must_use]
    pub fn regions(self, regions: &DragRegions) -> DragRegions {
        DragRegions {
            draggable: regions
                .draggable
                .iter()
                .map(|area| self.outward_box(*area))
                .collect(),
            no_drag: regions
                .no_drag
                .iter()
                .map(|area| self.outward_box(*area))
                .collect(),
            caption_controls: regions
                .caption_controls
                .iter()
                .map(|caption| CaptionRegion {
                    control: caption.control,
                    bounds: self.outward_box(caption.bounds),
                })
                .collect(),
        }
    }

    fn outward_rect(self, rect: Rect) -> Rect {
        let factor = self.narrow();
        Rect {
            x: rect.x * factor,
            y: rect.y * factor,
            w: rect.w * factor,
            h: rect.h * factor,
        }
    }

    fn document(self, document: ImeDocument) -> ImeDocument {
        let factor = self.narrow();
        ImeDocument {
            area: self.outward_rect(document.area),
            geometry: ImeGeometry {
                clip: self.outward_rect(document.geometry.clip),
                lines: document
                    .geometry
                    .lines
                    .into_iter()
                    .map(|line| ImeLine {
                        top: line.top * factor,
                        bottom: line.bottom * factor,
                        stops: line
                            .stops
                            .into_iter()
                            .map(|stop| ImeStop {
                                x: stop.x * factor,
                                ..stop
                            })
                            .collect(),
                    })
                    .collect(),
            },
            ..document
        }
    }

    #[must_use]
    pub fn ime(self, command: ImeCommand) -> ImeCommand {
        match command {
            ImeCommand::Enable(document) => ImeCommand::Enable(self.document(document)),
            ImeCommand::Update(document) => ImeCommand::Update(self.document(document)),
            ImeCommand::Disable
            | ImeCommand::Reconvert
            | ImeCommand::CommitComposition
            | ImeCommand::CancelComposition => command,
        }
    }
}
