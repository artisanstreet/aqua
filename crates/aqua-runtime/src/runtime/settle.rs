use aqua_protocol::probe::{self, Phase};

use super::{Runtime, RuntimeError};

#[derive(Clone, Copy)]
enum SettleStep {
    SelectionScroll,
    ScrollLift,
}

const STEPS: [SettleStep; 2] = [SettleStep::SelectionScroll, SettleStep::ScrollLift];

impl Runtime {
    pub(super) fn settle(&mut self) -> Result<(), RuntimeError> {
        self.lay_out_frame()?;
        aqua_core::checkpoint::reach();
        if STEPS.map(|step| self.take_step(step)).contains(&true) {
            self.lay_out_frame()?;
            if let Some(view) = self.content.view.as_mut() {
                view.observe_collection_scrolls(&self.tree);
            }
        }
        Ok(())
    }

    fn take_step(&mut self, step: SettleStep) -> bool {
        match step {
            SettleStep::SelectionScroll => self.advance_text_selection(),
            SettleStep::ScrollLift => self.lift_scroll(),
        }
    }

    fn lay_out_frame(&mut self) -> Result<(), RuntimeError> {
        let _span = probe::span(Phase::Layout);
        self.layout().map_err(RuntimeError::Build)
    }
}
