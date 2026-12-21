use std::time::{Duration, Instant};

use aqua_gpu_vulkan::hal::selection::{
    choose_excluding, Adapter, AdapterId, AdapterPreference, Candidate, Fitness,
};
use aqua_gpu_vulkan::window::losses::{Losses, Verdict, LOSS_SPAN};

#[test]
fn a_second_card_with_the_same_name_can_recover_after_the_first_is_excluded() {
    let start = Instant::now();
    let at = |seconds: u64| start + Duration::from_secs(seconds);
    let mut losses = Losses::default();
    let cards = [1, 2].map(|id| Candidate {
        id: AdapterId([id; 16]),
        name: "Radeon".to_owned(),
        kind: Adapter::Discrete,
        fitness: Fitness::Usable,
    });
    let [first, second] = &cards;
    let choose =
        |losses: &Losses| choose_excluding(&AdapterPreference::Hardware, &cards, losses.excluded());
    assert_eq!(losses.record(first.id, &first.name, at(0)), Verdict::Retry);
    assert_eq!(
        losses.record(second.id, &second.name, at(1)),
        Verdict::Retry
    );
    assert_eq!(losses.record(first.id, &first.name, at(2)), Verdict::Retry);
    assert!(losses.excluded().is_empty());
    assert_eq!(choose(&losses), Some(0));
    assert_eq!(
        losses.record(first.id, &first.name, at(3)),
        Verdict::Exclude
    );
    assert_eq!(choose(&losses), Some(1));
    assert_eq!(
        losses.record(second.id, &second.name, at(4)),
        Verdict::Retry
    );
    assert_eq!(
        losses.record(second.id, &second.name, at(3) + LOSS_SPAN * 10),
        Verdict::Retry
    );
    assert_eq!(choose(&losses), Some(1));
}

#[test]
fn losses_spread_wider_than_the_span_never_exclude_an_adapter() {
    let start = Instant::now();
    let mut losses = Losses::default();
    for step in 0..10 {
        let at = start + (LOSS_SPAN / 2 + Duration::from_secs(1)) * step;
        assert_eq!(
            losses.record(AdapterId([1; 16]), "Radeon", at),
            Verdict::Retry,
            "loss {step}"
        );
    }
    assert!(losses.excluded().is_empty());
}
