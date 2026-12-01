use aqua_core::{DisplayItem, InputEvent, NodeId, Size};
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::element::Element;

use crate::{Scope, UiApp, UiAppError};

pub use aqua_ui::tree::FrameStats as FrameReport;

pub struct TestApp {
    ui: UiApp,
}

pub struct Snapshot {
    pub items: Vec<(NodeId, DisplayItem)>,
    pub report: FrameReport,
}

impl TestApp {
    pub fn mount<E: Into<Element>>(setup: impl FnOnce(&Scope) -> E) -> Result<Self, UiAppError> {
        let mut ui = UiApp::new(SharedFonts::new(), SharedRuns::new());
        let prefs = aqua_protocol::prefs::SystemPrefs::fallback();
        let config = crate::Config::default()
            .headless(true)
            .resolve(&prefs)
            .expect("invariant: the default headless configuration resolves");
        crate::services::install(ui.scope(), &config, &prefs);
        ui.scope()
            .provide(ui.scope().stored(crate::ImageAssets::default()));
        ui.mount(|scope| setup(&Scope(scope.clone())).into())?;
        Ok(Self { ui })
    }

    pub fn input(&mut self, event: &InputEvent) -> bool {
        self.ui.handle_input(event)
    }

    pub fn frame(&mut self, size: Size, scale: f32) -> Result<Snapshot, UiAppError> {
        self.ui.set_viewport(size.w, size.h, scale);
        self.ui.build_frame()?;
        Ok(Snapshot {
            items: self
                .ui
                .scene()
                .ordered()
                .map(|(id, item)| (id, item.clone()))
                .collect(),
            report: self.ui.frame_stats(),
        })
    }
}
