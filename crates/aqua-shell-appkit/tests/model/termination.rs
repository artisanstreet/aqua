use aqua_protocol::WindowId;
use aqua_shell_appkit::model::termination::{Reply, Termination, Verdict};

fn ids(raw: &[u64]) -> Vec<WindowId> {
    raw.iter()
        .map(|raw| WindowId::new(*raw).expect("test ids are nonzero"))
        .collect()
}

#[test]
fn an_app_without_windows_terminates_at_once() {
    assert_eq!(Termination::ask(&[]), (Termination::Idle, Reply::Now));
}

#[test]
fn closing_every_window_lets_the_logout_continue() {
    let (asked, reply) = Termination::ask(&ids(&[1, 2]));
    assert_eq!(reply, Reply::Later);
    assert_eq!(asked.settle(&[]), (Termination::Idle, Verdict::Terminate));
}

#[test]
fn a_window_that_stays_open_after_its_close_request_cancels_the_logout() {
    let (asked, _) = Termination::ask(&ids(&[1, 2]));
    assert_eq!(
        asked.settle(&ids(&[2])),
        (Termination::Idle, Verdict::Cancel)
    );
}

#[test]
fn a_window_opened_while_closing_keeps_the_answer_pending_until_it_closes() {
    let (asked, _) = Termination::ask(&ids(&[1]));
    let (waiting, verdict) = asked.settle(&ids(&[3]));
    assert_eq!(verdict, Verdict::Undecided);
    assert_eq!(waiting.settle(&[]), (Termination::Idle, Verdict::Terminate));
}
