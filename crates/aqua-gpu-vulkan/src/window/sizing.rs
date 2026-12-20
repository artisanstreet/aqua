use aqua_graph::Extent;

pub const CAPACITY_STEP: u32 = 128;
pub const MAX_SLACK: u32 = 384;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sizing {
    Exact,
    Slack,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    Reuse,
    Allocate(Extent),
}

fn stepped(length: u32) -> u32 {
    length.max(1).div_ceil(CAPACITY_STEP) * CAPACITY_STEP
}

fn within(capacity: u32, wanted: u32) -> bool {
    wanted <= capacity && capacity - wanted <= MAX_SLACK
}

pub fn fit(sizing: Sizing, capacity: Extent, wanted: Extent) -> Fit {
    match sizing {
        Sizing::Exact if capacity == wanted => Fit::Reuse,
        Sizing::Exact => Fit::Allocate(wanted),
        Sizing::Slack
            if within(capacity.width, wanted.width) && within(capacity.height, wanted.height) =>
        {
            Fit::Reuse
        }
        Sizing::Slack => Fit::Allocate(Extent {
            width: stepped(wanted.width),
            height: stepped(wanted.height),
        }),
    }
}

pub fn settle(capacity: Extent, extent: Extent) -> Fit {
    fit(Sizing::Exact, capacity, extent)
}
