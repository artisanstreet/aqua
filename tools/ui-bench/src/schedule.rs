#[derive(Clone, Copy, Debug)]
pub struct Slot {
    pub launch: usize,
    pub round: u32,
    pub program: usize,
    pub condition: usize,
}

pub fn schedule(programs: usize, conditions: usize, trials: u32) -> Vec<Slot> {
    let mut slots = Vec::new();
    for round in 0..=trials {
        let offset = round.saturating_sub(1) as usize;
        for position in 0..programs {
            let program = (offset + position) % programs;
            for step in 0..conditions {
                slots.push(Slot {
                    launch: slots.len() + 1,
                    round,
                    program,
                    condition: (offset + program + step) % conditions,
                });
            }
        }
    }
    slots
}
