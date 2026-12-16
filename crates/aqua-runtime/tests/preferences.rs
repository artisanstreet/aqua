use aqua_protocol::prefs::TextScale;
use aqua_protocol::{Machine, OsPreferences, RuntimeInput, ShellEvent};
use aqua_runtime::Runtime;
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::element::ui::{Container, Text as UiText};
use aqua_ui::motion::ReducedMotion;
use aqua_ui::style::{px, Style};

#[test]
fn motion_policy_transitions_bidirectionally_via_preferences() {
    let mut rt = Runtime::new(SharedFonts::new_lazy(), SharedRuns::new());
    assert_eq!(rt.host().motion().reduced_motion(), ReducedMotion::Full);

    // Enable reduced motion via ShellEvent::Preferences
    let mut prefs = OsPreferences {
        reduced_motion: true,
        ..OsPreferences::default()
    };
    rt.step(RuntimeInput::Shell(ShellEvent::Preferences(prefs)));
    assert_eq!(rt.host().motion().reduced_motion(), ReducedMotion::Reduce);

    // Disable reduced motion via ShellEvent::Preferences (bidirectional!)
    prefs.reduced_motion = false;
    rt.step(RuntimeInput::Shell(ShellEvent::Preferences(prefs)));
    assert_eq!(rt.host().motion().reduced_motion(), ReducedMotion::Full);

    // Direct API transitions in both directions
    rt.set_motion_policy(true);
    assert_eq!(rt.host().motion().reduced_motion(), ReducedMotion::Reduce);
    rt.set_motion_policy(false);
    assert_eq!(rt.host().motion().reduced_motion(), ReducedMotion::Full);
}

#[test]
fn preferences_text_scale_propagates_to_tree_and_relayouts() {
    let mut rt = Runtime::new(SharedFonts::new_lazy(), SharedRuns::new());
    rt.set_viewport(320.0, 480.0, 1.0);
    rt.mount(|_| {
        Container::new()
            .style(Style::new().width(px(320.0)))
            .child(
                UiText::builder()
                    .arg("Accessible text scaling wraps cleanly inside a narrow 320px viewport.")
                    .wrap(true)
                    .font_size(16.0)
                    .build(),
            )
            .build()
    })
    .expect("mount succeeds");
    rt.build_frame().expect("100% frame builds");

    let text_id = rt
        .tree()
        .traverse()
        .into_iter()
        .find(|&id| {
            matches!(
                rt.tree().get(id).map(|r| &r.kind),
                Some(aqua_ui::tree::NodeKind::Text(_))
            )
        })
        .expect("text node exists");
    let rect_100 = rt.tree().rect(text_id).expect("rect at 100%");
    assert_eq!(rt.text_scale(), 1.0);
    assert!(
        rect_100.w <= 320.0 + 0.5,
        "no horizontal overflow at 100%: {}",
        rect_100.w
    );

    // Update text_scale to 200% via ShellEvent::Preferences
    rt.step(RuntimeInput::Shell(ShellEvent::Preferences(
        OsPreferences {
            text_scale: TextScale::from_percent(200),
            ..OsPreferences::default()
        },
    )));
    assert_eq!(rt.text_scale(), 2.0);
    assert_eq!(rt.tree().text_scale(), 2.0);

    rt.build_frame().expect("200% frame builds");
    let rect_200 = rt.tree().rect(text_id).expect("rect at 200%");
    assert!(
        rect_200.w <= 320.0 + 0.5,
        "text reflows without horizontal overflow at 200% in 320px: {}",
        rect_200.w
    );
    assert!(
        rect_200.h > rect_100.h,
        "scaled text grows vertically after reflow: {} -> {}",
        rect_100.h,
        rect_200.h
    );
}
