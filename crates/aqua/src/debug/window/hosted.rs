use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;

use aqua_text::{SharedFonts, SharedRuns};

use super::View;
use crate::render::host::RenderStats;
use crate::render::link::{InitFactory, RenderContext};

struct Shared {
    view: Mutex<View>,
    open: AtomicBool,
}

impl Shared {
    fn view(&self) -> MutexGuard<'_, View> {
        self.view
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

pub struct PanelWindow {
    shared: Arc<Shared>,
    thread: JoinHandle<()>,
}

#[derive(Debug, thiserror::Error)]
#[error("the debug panel thread could not start: {source}")]
pub struct SpawnError {
    #[source]
    source: std::io::Error,
}

impl PanelWindow {
    pub fn spawn(
        factory: InitFactory,
        view: View,
        fonts: SharedFonts,
        runs: SharedRuns,
    ) -> Result<PanelWindow, SpawnError> {
        let shared = Arc::new(Shared {
            view: Mutex::new(view),
            open: AtomicBool::new(true),
        });
        let driven = shared.clone();
        let thread = std::thread::Builder::new()
            .name("AquaDebug".into())
            .spawn(move || run(factory, &driven, fonts, runs))
            .map_err(|source| SpawnError { source })?;
        Ok(PanelWindow { shared, thread })
    }

    pub fn resize(&self, size: aqua_core::Size, scale: f32) {
        let mut view = self.shared.view();
        view.size = size;
        view.scale = scale;
    }

    pub fn observe(&self, refresh: Option<u64>, observed: aqua_core::Size) {
        let mut view = self.shared.view();
        view.refresh = refresh;
        view.observed = observed;
    }

    pub fn running(&self) -> bool {
        !self.thread.is_finished()
    }

    pub fn close(self) {
        self.shared.open.store(false, Ordering::Release);
        if let Err(panic) = self.thread.join() {
            std::panic::resume_unwind(panic);
        }
    }
}

fn run(factory: InitFactory, shared: &Shared, fonts: SharedFonts, runs: SharedRuns) {
    let (_externals, receiver) = channel();
    let init = factory(RenderContext {
        externals: receiver,
        stats: Arc::new(RenderStats::default()),
        composition: Arc::new(|_| {}),
        render: Arc::new(|| {}),
    });
    let target = match init() {
        Ok(target) => target,
        Err(error) => {
            eprintln!("aqua: debug panel renderer failed: {error}");
            return;
        }
    };
    super::drive(target, fonts, runs, || {
        shared.open.load(Ordering::Acquire).then(|| *shared.view())
    });
}
