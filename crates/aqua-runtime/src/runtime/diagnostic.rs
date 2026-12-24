use std::collections::HashSet;
use std::fmt;
use std::mem::Discriminant;
use std::panic::Location;

use aqua_core::NodeId;
use aqua_protocol::{RenderDiagnostic, RenderDiagnosticKind};
use aqua_reactive::GraphDiagnostic;
use aqua_ui::UiDiagnostic;

use super::Runtime;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LocatedRender {
    pub diagnostic: RenderDiagnostic,
    pub at: Option<&'static Location<'static>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Diagnostic {
    Graph(GraphDiagnostic),
    Ui(UiDiagnostic),
    Render(LocatedRender),
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Graph(diagnostic) => diagnostic.fmt(f),
            Self::Ui(diagnostic) => diagnostic.fmt(f),
            Self::Render(LocatedRender {
                diagnostic,
                at: Some(at),
            }) => write!(f, "{at}: {}", diagnostic.kind),
            Self::Render(LocatedRender {
                diagnostic,
                at: None,
            }) => write!(f, "{:?}: {}", diagnostic.node, diagnostic.kind),
        }
    }
}

#[derive(PartialEq, Eq, Hash)]
enum Place {
    Source(&'static Location<'static>),
    Node(NodeId),
}

#[derive(PartialEq, Eq, Hash)]
enum Cause {
    Graph(Discriminant<GraphDiagnostic>, Place),
    Ui(Discriminant<UiDiagnostic>, Place),
    Render(Discriminant<RenderDiagnosticKind>, Place),
}

impl Diagnostic {
    fn cause(&self) -> Cause {
        match self {
            Self::Graph(diagnostic) => Cause::Graph(
                std::mem::discriminant(diagnostic),
                Place::Source(diagnostic.at()),
            ),
            Self::Ui(diagnostic) => Cause::Ui(
                std::mem::discriminant(diagnostic),
                Place::Source(diagnostic.at()),
            ),
            Self::Render(LocatedRender { diagnostic, at }) => Cause::Render(
                std::mem::discriminant(&diagnostic.kind),
                at.map_or(Place::Node(diagnostic.node), Place::Source),
            ),
        }
    }
}

#[derive(Default)]
pub(super) struct Diagnostics {
    pending: Vec<Diagnostic>,
    reported: HashSet<Cause>,
}

impl Diagnostics {
    fn report(&mut self, diagnostic: Diagnostic) {
        if self.reported.insert(diagnostic.cause()) {
            self.pending.push(diagnostic);
        }
    }
}

impl Runtime {
    pub fn take_diagnostics(&mut self) -> Vec<Diagnostic> {
        self.collect_diagnostics();
        std::mem::take(&mut self.diagnostics.pending)
    }

    pub(super) fn collect_diagnostics(&mut self) {
        if !cfg!(debug_assertions) {
            return;
        }
        for diagnostic in self.runtime.take_diagnostics() {
            self.diagnostics.report(Diagnostic::Graph(diagnostic));
        }
        for diagnostic in self.tree.take_diagnostics() {
            self.diagnostics.report(Diagnostic::Ui(diagnostic));
        }
    }

    pub(super) fn report_render(&mut self, diagnostic: RenderDiagnostic) {
        let at = self
            .frame
            .scene_order
            .iter()
            .find(|(_, scene)| *scene == diagnostic.node)
            .and_then(|(key, _)| self.tree.origin(key.node()));
        self.diagnostics
            .report(Diagnostic::Render(LocatedRender { diagnostic, at }));
    }
}
