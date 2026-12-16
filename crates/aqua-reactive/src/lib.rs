#![forbid(unsafe_code)]

pub mod collection;
mod graph;
mod indexed_set;
pub mod read_check;
mod resource;
mod runtime;
mod signals;

pub use graph::NodeId;
pub use resource::{
    CompleteOutcome, FetchRequest, FetchTicket, Resource, ResourceState, StaleReason,
};
pub use runtime::{FlushReport, GraphError, GraphStats, Retention, Runtime, Scope};
pub use signals::{DepTuple, Deps, EffectHandle, ReadSignal, Stored, Tracked, WriteSignal};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BindingCause {
    pub source: NodeId,
    pub version: u64,
}

pub trait BindingSink<T>: 'static {
    fn write(&mut self, value: &T, cause: BindingCause);
}
