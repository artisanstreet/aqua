use std::cell::RefCell;
use std::marker::PhantomData;
use std::rc::Rc;

use crate::diagnostic::WriteSite;
use crate::graph::{NodeId, Slot};
use crate::runtime::{lookup_cell, lookup_graph, GraphError, GraphRef, RuntimeId};

pub(crate) struct ValueCell<T> {
    pub value: T,
    pub version: u64,
    pub disposed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Same,
    Changed,
}

impl From<()> for Change {
    fn from((): ()) -> Self {
        Change::Changed
    }
}

pub struct ReadSignal<T> {
    pub(crate) runtime: RuntimeId,
    pub(crate) node: NodeId,
    pub(crate) slot: Slot,
    pub(crate) created_at: &'static std::panic::Location<'static>,
    pub(crate) _marker: PhantomData<fn() -> T>,
}

impl<T> Clone for ReadSignal<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for ReadSignal<T> {}

impl<T> ReadSignal<T> {
    pub fn node_id(&self) -> NodeId {
        self.node
    }

    pub(crate) fn same_graph(&self, other: &GraphRef) -> bool {
        self.runtime == other.runtime_id
            && lookup_graph(self.runtime)
                .and_then(|g| g.upgraded())
                .zip(other.upgraded())
                .is_some_and(|(a, b)| Rc::ptr_eq(&a, &b))
    }
}

impl<T: 'static> ReadSignal<T> {
    pub fn is_live(&self) -> bool {
        self.try_version().is_some()
    }

    pub fn try_version(&self) -> Option<u64> {
        let cell = self.cell()?;
        Some(cell.borrow().version)
    }

    pub fn version(&self) -> u64 {
        self.try_version().unwrap_or_else(|| {
            panic!(
                "aqua-reactive: version() on dead signal node {:?} (runtime dropped or scope disposed)",
                self.node
            )
        })
    }

    pub(crate) fn cell(&self) -> Option<Rc<RefCell<ValueCell<T>>>> {
        lookup_cell::<T>(self.runtime, self.node, self.slot)
    }

    pub fn with<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        crate::read_check::note_read(self.node, self.created_at);
        let graph = lookup_graph(self.runtime).unwrap_or_else(|| {
            panic!(
                "aqua-reactive: with() on dead signal node {:?} (runtime dropped)",
                self.node
            )
        });
        let inner = graph.upgraded().unwrap_or_else(|| {
            panic!(
                "aqua-reactive: with() on dead signal node {:?} (runtime dropped)",
                self.node
            )
        });
        if !inner.borrow().handle_live(self.node, self.slot) {
            panic!(
                "aqua-reactive: with() on dead signal node {:?} (scope disposed)",
                self.node
            );
        }
        let cell = lookup_cell::<T>(self.runtime, self.node, self.slot)
            .unwrap_or_else(|| panic!("aqua-reactive: with() on dead signal node {:?}", self.node));
        let guard = cell.borrow();
        if guard.disposed {
            panic!("aqua-reactive: with() on dead signal node {:?}", self.node);
        }
        f(&guard.value)
    }
}

impl<T: Clone + 'static> ReadSignal<T> {
    pub fn try_get(&self) -> Option<T> {
        crate::read_check::note_read(self.node, self.created_at);
        let cell = self.cell()?;
        let cell = cell.borrow();
        if cell.disposed {
            None
        } else {
            Some(cell.value.clone())
        }
    }

    pub fn get(&self) -> T {
        self.try_get().unwrap_or_else(|| {
            panic!(
                "aqua-reactive: get() on dead signal node {:?} (runtime dropped or scope disposed; use try_get() for fallible reads)",
                self.node
            )
        })
    }

    pub fn snapshot(&self) -> Option<T> {
        self.try_get()
    }
}

pub struct WriteSignal<T> {
    pub(crate) runtime: RuntimeId,
    pub(crate) node: NodeId,
    pub(crate) slot: Slot,
    pub(crate) _marker: PhantomData<fn(T)>,
}

impl<T> Clone for WriteSignal<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for WriteSignal<T> {}

impl<T: Clone + 'static> WriteSignal<T> {
    pub fn node_id(&self) -> NodeId {
        self.node
    }

    pub fn is_live(&self) -> bool {
        lookup_graph(self.runtime)
            .and_then(|g| g.upgraded())
            .is_some_and(|inner| inner.borrow().handle_live(self.node, self.slot))
    }

    #[track_caller]
    pub fn set(&self, value: T) {
        if let Err(e) = self.try_set(value) {
            panic!("aqua-reactive: set() failed: {e:?}");
        }
    }

    pub(crate) fn check_writable(&self) -> Result<(), GraphError> {
        self.check_writable_graph().map(|_| ())
    }

    pub(crate) fn check_writable_graph(&self) -> Result<GraphRef, GraphError> {
        let graph = lookup_graph(self.runtime).ok_or(GraphError::RuntimeDropped)?;
        let inner = graph.upgraded().ok_or(GraphError::RuntimeDropped)?;
        {
            let guard = inner.borrow();
            if !guard.handle_live(self.node, self.slot) {
                return Err(GraphError::Disposed(format!(
                    "write to dead signal node {:?}",
                    self.node
                )));
            }
            if guard.derive_depth > 0 {
                return Err(GraphError::DerivedWrite(format!(
                    "write to signal node {:?} rejected: derived computations are pure and read-only; move the write into an effect, an event handler, or setup code",
                    self.node
                )));
            }
        }
        Ok(graph)
    }

    #[track_caller]
    pub fn try_set(&self, value: T) -> Result<(), GraphError> {
        let graph = self.check_writable_graph()?;
        let cell = lookup_cell::<T>(self.runtime, self.node, self.slot).ok_or_else(|| {
            GraphError::Disposed(format!("write to dead signal node {:?}", self.node))
        })?;
        {
            let mut cell = cell.borrow_mut();
            cell.value = value;
            cell.version = cell.version.wrapping_add(1);
        }
        graph.note_changed(self.node, WriteSite::here::<T>());
        Ok(())
    }

    #[track_caller]
    pub fn update<R: Into<Change>>(&self, f: impl FnOnce(&mut T) -> R) {
        if let Err(e) = self.try_update(f) {
            panic!("aqua-reactive: update() failed: {e:?}");
        }
    }

    #[track_caller]
    pub fn try_update<R: Into<Change>>(
        &self,
        f: impl FnOnce(&mut T) -> R,
    ) -> Result<(), GraphError> {
        let graph = self.check_writable_graph()?;
        let cell = lookup_cell::<T>(self.runtime, self.node, self.slot).ok_or_else(|| {
            GraphError::Disposed(format!("update of dead signal node {:?}", self.node))
        })?;
        let change = {
            let mut cell = cell.borrow_mut();
            let change = f(&mut cell.value).into();
            if change == Change::Changed {
                cell.version = cell.version.wrapping_add(1);
            }
            change
        };
        if change == Change::Changed {
            graph.note_changed(self.node, WriteSite::here::<T>());
        }
        Ok(())
    }
}

impl<T: Clone + PartialEq + 'static> WriteSignal<T> {
    #[track_caller]
    pub fn set_if_changed(&self, value: T) -> bool {
        let equal = match lookup_graph(self.runtime).and_then(|g| g.upgraded()) {
            Some(inner) => {
                let guard = inner.borrow();
                if !guard.handle_live(self.node, self.slot) {
                    panic!(
                        "aqua-reactive: set_if_changed() on dead signal node {:?}",
                        self.node
                    );
                }
                drop(guard);
                let cell =
                    lookup_cell::<T>(self.runtime, self.node, self.slot).unwrap_or_else(|| {
                        panic!(
                            "aqua-reactive: set_if_changed() on dead signal node {:?}",
                            self.node
                        )
                    });

                cell.borrow().value == value
            }
            None => panic!("aqua-reactive: set_if_changed() after Runtime was dropped"),
        };
        if equal {
            return false;
        }
        self.set(value);
        true
    }
}

pub struct Stored<T> {
    pub(crate) runtime: RuntimeId,
    pub(crate) node: NodeId,
    pub(crate) slot: Slot,
    pub(crate) _marker: PhantomData<fn(T) -> T>,
}

impl<T> Clone for Stored<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Stored<T> {}

impl<T: 'static> Stored<T> {
    pub fn is_live(&self) -> bool {
        lookup_graph(self.runtime)
            .and_then(|g| g.upgraded())
            .is_some_and(|inner| inner.borrow().handle_live(self.node, self.slot))
    }

    pub fn with<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        let cell = lookup_cell::<T>(self.runtime, self.node, self.slot).unwrap_or_else(|| {
            panic!("aqua-reactive: Stored::with() on dead node {:?}", self.node)
        });
        let guard = cell.borrow();
        if guard.disposed {
            panic!(
                "aqua-reactive: Stored::with() on disposed node {:?}",
                self.node
            );
        }
        f(&guard.value)
    }

    pub fn update<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        let cell = lookup_cell::<T>(self.runtime, self.node, self.slot).unwrap_or_else(|| {
            panic!(
                "aqua-reactive: Stored::update() on dead node {:?}",
                self.node
            )
        });
        let mut guard = cell.borrow_mut();
        if guard.disposed {
            panic!(
                "aqua-reactive: Stored::update() on disposed node {:?}",
                self.node
            );
        }
        f(&mut guard.value)
    }

    pub fn set(&self, value: T) {
        self.update(|slot| *slot = value);
    }
}

impl<T: Clone + 'static> Stored<T> {
    pub fn try_get(&self) -> Option<T> {
        let graph = lookup_graph(self.runtime)?;
        let inner = graph.upgraded()?;
        if !inner.borrow().handle_live(self.node, self.slot) {
            return None;
        }
        let cell = lookup_cell::<T>(self.runtime, self.node, self.slot)?;
        let guard = cell.borrow();
        if guard.disposed {
            None
        } else {
            Some(guard.value.clone())
        }
    }

    pub fn get(&self) -> T {
        self.try_get()
            .unwrap_or_else(|| panic!("aqua-reactive: Stored::get() on dead node {:?}", self.node))
    }
}

#[derive(Clone, Copy)]
pub struct EffectHandle {
    pub(crate) runtime: RuntimeId,
    pub(crate) node: NodeId,
    pub(crate) slot: Slot,
}

impl EffectHandle {
    pub fn node_id(&self) -> NodeId {
        self.node
    }

    pub fn is_live(&self) -> bool {
        lookup_graph(self.runtime)
            .and_then(|g| g.upgraded())
            .is_some_and(|inner| inner.borrow().handle_live(self.node, self.slot))
    }

    pub fn dispose(self) {
        if let Some(graph) = lookup_graph(self.runtime) {
            graph.dispose_node(self.node);
        }
    }
}

pub struct Tracked<T>(pub(crate) ReadSignal<T>);

impl<T> Clone for Tracked<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Tracked<T> {}

impl<T: 'static> Tracked<T> {
    pub fn with<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        self.0.with(f)
    }
}

impl<T: Clone + 'static> Tracked<T> {
    pub fn get(&self) -> T {
        self.0.get()
    }

    pub fn try_get(&self) -> Option<T> {
        self.0.try_get()
    }
}

pub struct Deps {
    pub(crate) runtime: RuntimeId,
    pub(crate) ids: Vec<NodeId>,
    pub(crate) version_probes: Vec<Box<dyn Fn() -> Option<u64>>>,
}

impl Deps {
    pub(crate) fn new(runtime: RuntimeId) -> Self {
        Self {
            runtime,
            ids: Vec::new(),
            version_probes: Vec::new(),
        }
    }

    pub fn track<T: Clone + 'static>(&mut self, signal: ReadSignal<T>) -> Tracked<T> {
        if signal.runtime != self.runtime {
            panic!(
                "aqua-reactive: Deps::track mixes handles from different Runtimes (rejected; signals carry runtime identity)"
            );
        }
        self.ids.push(signal.node);
        let cell = signal.cell().map(|cell| Rc::downgrade(&cell));
        self.version_probes.push(Box::new(move || {
            let cell = cell.as_ref()?.upgrade()?;
            let guard = cell.borrow();
            (!guard.disposed).then_some(guard.version)
        }));
        Tracked(signal)
    }

    pub(crate) fn push_versions(&self, out: &mut Vec<u64>) -> bool {
        out.clear();
        for probe in &self.version_probes {
            let Some(v) = probe() else {
                return false;
            };
            out.push(v);
        }
        true
    }
}

pub trait DepTuple: Clone + 'static {
    type Values;
    fn ids(&self) -> Vec<NodeId>;
    fn snapshot(&self) -> Self::Values;
    fn all_live(&self) -> bool;
    fn push_versions(&self, out: &mut Vec<u64>);
    fn versions_match(&self, other: &[u64]) -> bool;
    #[doc(hidden)]
    fn __graph_ptrs(&self) -> Vec<*const ()>;
}

macro_rules! impl_dep_tuple {
    ( $($idx:tt $T:ident),+ ) => {
        impl<$($T: Clone + 'static),+> DepTuple for ($(ReadSignal<$T>,)+) {
            type Values = ($($T,)+);
            fn ids(&self) -> Vec<NodeId> {
                vec![$(self.$idx.node,)+]
            }
            fn push_versions(&self, out: &mut Vec<u64>) {
                $( out.push(self.$idx.try_version().unwrap_or(0)); )+
            }
            fn versions_match(&self, other: &[u64]) -> bool {
                let mut i = 0;
                $(
                    if other.get(i) != Some(&self.$idx.try_version().unwrap_or(0)) {
                        return false;
                    }
                    i += 1;
                )+
                i == other.len()
            }
            fn snapshot(&self) -> Self::Values {
                ($(self.$idx.get(),)+)
            }
            fn all_live(&self) -> bool {
                let mut ok = true;
                $( ok = ok && self.$idx.is_live(); )+
                ok
            }
            fn __graph_ptrs(&self) -> Vec<*const ()> {
                vec![$(
                    lookup_graph(self.$idx.runtime)
                        .and_then(|g| g.upgraded())
                        .map(|rc| Rc::as_ptr(&rc) as *const ())
                        .unwrap_or(std::ptr::null()),
                )+]
            }
        }
    };
}

impl_dep_tuple!(0 A);
impl_dep_tuple!(0 A, 1 B);
impl_dep_tuple!(0 A, 1 B, 2 C);
impl_dep_tuple!(0 A, 1 B, 2 C, 3 D);
impl_dep_tuple!(0 A, 1 B, 2 C, 3 D, 4 E);
impl_dep_tuple!(0 A, 1 B, 2 C, 3 D, 4 E, 5 F);
impl_dep_tuple!(0 A, 1 B, 2 C, 3 D, 4 E, 5 F, 6 G);
impl_dep_tuple!(0 A, 1 B, 2 C, 3 D, 4 E, 5 F, 6 G, 7 H);
