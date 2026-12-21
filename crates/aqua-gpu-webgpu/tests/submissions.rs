#[path = "../src/submissions.rs"]
mod submissions;

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use submissions::Submissions;

fn counted(submissions: &Submissions) -> Arc<AtomicU32> {
    let wakes = Arc::new(AtomicU32::new(0));
    let counter = wakes.clone();
    submissions.set_waker(Arc::new(move || {
        counter.fetch_add(1, Ordering::Relaxed);
    }));
    wakes
}

#[test]
fn a_finished_submission_frees_the_queue_and_reports_its_latency() {
    let submissions = Submissions::default();
    let wakes = counted(&submissions);
    let ticket = submissions.begin();
    assert!(submissions.pending());
    submissions.finish(ticket, Duration::from_millis(3));
    assert!(!submissions.pending());
    assert_eq!(submissions.latency(), Some(Duration::from_millis(3)));
    assert_eq!(wakes.load(Ordering::Relaxed), 1);
}

#[test]
fn an_older_frame_finishing_does_not_free_the_queue_for_a_newer_one() {
    let submissions = Submissions::default();
    let first = submissions.begin();
    let second = submissions.begin();
    submissions.finish(first, Duration::from_millis(1));
    assert!(submissions.pending());
    submissions.finish(second, Duration::from_millis(2));
    assert!(!submissions.pending());
}

#[test]
fn a_replaced_device_does_not_leave_the_loop_waiting_for_the_lost_queue() {
    let submissions = Submissions::default();
    let wakes = counted(&submissions);
    let lost = submissions.begin();
    submissions.abandon();
    assert!(!submissions.pending());
    assert_eq!(wakes.load(Ordering::Relaxed), 1);
    let next = submissions.begin();
    submissions.finish(lost, Duration::from_secs(9));
    assert!(submissions.pending());
    submissions.finish(next, Duration::from_millis(2));
    assert_eq!(submissions.latency(), Some(Duration::from_millis(2)));
}

#[test]
fn an_idle_canvas_wakes_for_a_replacement_even_if_the_lost_queue_never_finishes() {
    let submissions = Submissions::default();
    let wakes = counted(&submissions);
    let lost = submissions.begin();
    submissions.lost();
    assert!(submissions.pending());
    submissions.repaint();
    assert!(!submissions.pending());
    assert!(submissions.needs_repaint());
    assert_eq!(wakes.load(Ordering::Relaxed), 1);
    submissions.finish(lost, Duration::from_secs(1));
    assert!(submissions.needs_repaint());
    submissions.abandon();
    assert!(!submissions.needs_repaint());
}

#[test]
fn validation_recovery_waits_until_the_previous_frame_has_finished() {
    let submissions = Submissions::default();
    let ticket = submissions.begin();
    submissions.repaint();
    assert!(submissions.pending());
    assert!(!submissions.needs_repaint());
    submissions.finish(ticket, Duration::from_millis(7));
    assert!(!submissions.pending());
    assert!(submissions.needs_repaint());
}
