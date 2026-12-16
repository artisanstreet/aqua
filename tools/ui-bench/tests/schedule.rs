use std::collections::BTreeSet;
use ui_bench::schedule::schedule;

#[test]
fn pairs_conditions_and_balances_both_positions_across_fifteen_rounds() {
    let slots = schedule(5, 3, 15);
    let mut positions = BTreeSet::new();
    for (round, batch) in slots.chunks(15).enumerate() {
        let mut programs = Vec::new();
        for (position, group) in batch.chunks(3).enumerate() {
            let program = group[0].program;
            assert!(!programs.contains(&program));
            programs.push(program);
            let mut seen = [false; 3];
            for (step, slot) in group.iter().enumerate() {
                assert_eq!(slot.launch, 1 + round * 15 + position * 3 + step);
                assert_eq!(slot.round as usize, round);
                assert_eq!(slot.program, program);
                assert!(!seen[slot.condition]);
                seen[slot.condition] = true;
                if round > 0 {
                    assert!(positions.insert((program, slot.condition, position, step)));
                }
            }
        }
    }
    assert_eq!(positions.len(), 5 * 3 * 5 * 3);
}
