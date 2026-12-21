use aqua_core::Modifiers;

const SIDES: [(Modifiers, isize, isize); 4] = [
    (Modifiers::CONTROL, 0xE0, 0xE4),
    (Modifiers::SHIFT, 0xE1, 0xE5),
    (Modifiers::ALT, 0xE2, 0xE6),
    (Modifiers::LOGO, 0xE3, 0xE7),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HeldModifiers(u8);

fn bit(usage: isize) -> Option<u8> {
    (0xE0..=0xE7).contains(&usage).then(|| 1 << (usage - 0xE0))
}

impl HeldModifiers {
    pub const NONE: Self = Self(0);

    fn holds(self, usage: isize) -> bool {
        bit(usage).is_some_and(|bit| self.0 & bit != 0)
    }

    #[must_use]
    pub fn pressed(self, usage: isize) -> Self {
        Self(self.0 | bit(usage).unwrap_or(0))
    }

    #[must_use]
    pub fn released(self, usage: isize) -> Self {
        Self(self.0 & !bit(usage).unwrap_or(0))
    }

    #[must_use]
    pub fn reconciled(self, reported: Modifiers) -> Self {
        SIDES
            .into_iter()
            .fold(self, |held, (modifier, left, right)| {
                match (
                    reported.contains(modifier),
                    held.holds(left) || held.holds(right),
                ) {
                    (false, _) => held.released(left).released(right),
                    (true, true) => held,
                    (true, false) => held.pressed(left),
                }
            })
    }

    #[must_use]
    pub fn modifiers(self) -> Modifiers {
        SIDES
            .into_iter()
            .filter(|(_, left, right)| self.holds(*left) || self.holds(*right))
            .fold(Modifiers::NONE, |held, (modifier, _, _)| {
                held.union(modifier)
            })
    }
}
