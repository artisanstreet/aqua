#![forbid(unsafe_code)]

pub mod collection;
mod diagnostic;
mod graph;
mod indexed_set;
pub mod read_check;
mod resource;
mod runtime;
mod signals;
mod trail;

pub use diagnostic::{GraphDiagnostic, Origin, WriteSite};
pub use graph::NodeId;
pub use resource::{
    CompleteOutcome, FetchRequest, FetchTicket, Resource, ResourceState, StaleReason,
};
pub use runtime::{FlushReport, GraphError, GraphStats, GraphWork, Retention, Runtime, Scope};
pub use signals::{Change, DepTuple, Deps, EffectHandle, ReadSignal, Stored, Tracked, WriteSignal};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BindingCause {
    pub source: NodeId,
    pub version: u64,
}

pub trait BindingSink<T>: 'static {
    fn write(&mut self, value: &T, cause: BindingCause);
}
