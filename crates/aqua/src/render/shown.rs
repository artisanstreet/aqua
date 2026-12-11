use aqua_core::geometry::Rect;
use aqua_graph::PaintCommand;

const MIN_PATCH_BUDGET: usize = 4096;
const PATCH_BUDGET_PER_BASE: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Patch {
    region: Rect,
    start: usize,
}

#[derive(Clone, Debug, Default)]
pub(crate) enum Shown {
    #[default]
    Unknown,
    Painted {
        commands: Vec<PaintCommand>,
        base: usize,
        last_patch: Option<Patch>,
    },
}

fn covers(outer: Rect, inner: Rect) -> bool {
    outer.x <= inner.x
        && outer.y <= inner.y
        && inner.right() <= outer.right()
        && inner.bottom() <= outer.bottom()
}

impl Shown {
    pub fn commands(&self) -> Option<&[PaintCommand]> {
        match self {
            Self::Unknown => None,
            Self::Painted { commands, .. } => Some(commands),
        }
    }

    pub fn is_known(&self) -> bool {
        matches!(self, Self::Painted { .. })
    }

    pub fn repaint(&mut self, commands: Vec<PaintCommand>) -> Vec<PaintCommand> {
        let base = commands.len();
        match std::mem::replace(
            self,
            Self::Painted {
                commands,
                base,
                last_patch: None,
            },
        ) {
            Self::Unknown => Vec::new(),
            Self::Painted { commands, .. } => commands,
        }
    }

    pub fn patch(&mut self, region: Rect, patch: &[PaintCommand]) {
        let Self::Painted {
            commands,
            base,
            last_patch,
        } = self
        else {
            return;
        };
        if let Some(previous) = last_patch.filter(|previous| covers(region, previous.region)) {
            commands.truncate(previous.start);
        }
        let start = commands.len();
        commands.reserve(patch.len() + 2);
        commands.push(PaintCommand::PushClip(region));
        commands.extend_from_slice(patch);
        commands.push(PaintCommand::PopClip);
        *last_patch = Some(Patch { region, start });
        let budget = base
            .saturating_mul(PATCH_BUDGET_PER_BASE)
            .max(MIN_PATCH_BUDGET);
        if commands.len() > budget {
            *self = Self::Unknown;
        }
    }

    pub fn forget(&mut self) {
        *self = Self::Unknown;
    }
}
