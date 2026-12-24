use aqua_protocol::WindowId;
use aqua_shell_uikit::model::scenes::{Command, SceneSupport, Scenes, SessionId};

fn window(raw: u64) -> WindowId {
    WindowId::new(raw).expect("test windows are numbered from one")
}

fn session(name: &str) -> SessionId {
    SessionId(name.into())
}

fn place(raw: u64, on: &str) -> Command {
    Command::Place {
        window: window(raw),
        session: session(on),
    }
}

fn two_windows() -> Scenes {
    let mut scenes = Scenes::new(SceneSupport::Multiple);
    scenes.connected(session("a"), None);
    assert_eq!(scenes.shown(window(1)), Some(place(1, "a")));
    assert_eq!(scenes.shown(window(2)), Some(Command::Request(window(2))));
    assert_eq!(
        scenes.connected(session("b"), Some(window(2))),
        vec![place(2, "b")]
    );
    scenes
}

#[test]
fn a_second_window_gets_a_scene_of_its_own() {
    let scenes = two_windows();
    assert_eq!(scenes.windows_on(&session("a")), vec![window(1)]);
    assert_eq!(scenes.windows_on(&session("b")), vec![window(2)]);
}

#[test]
fn windows_shown_before_the_first_scene_connects_are_all_placed() {
    let mut scenes = Scenes::new(SceneSupport::Multiple);
    assert_eq!(scenes.shown(window(1)), None);
    assert_eq!(scenes.shown(window(2)), None);
    assert_eq!(
        scenes.connected(session("a"), None),
        vec![place(1, "a"), Command::Request(window(2))]
    );
}

#[test]
fn devices_with_one_scene_stack_their_windows_and_restore_them_together() {
    let mut scenes = Scenes::new(SceneSupport::Single);
    scenes.connected(session("a"), None);
    assert_eq!(scenes.shown(window(1)), Some(place(1, "a")));
    assert_eq!(scenes.shown(window(2)), Some(place(2, "a")));
    assert_eq!(
        scenes.disconnected(&session("a")),
        vec![window(1), window(2)]
    );
    assert_eq!(
        scenes.connected(session("fresh"), None),
        vec![place(1, "fresh"), place(2, "fresh")]
    );
}

#[test]
fn a_refused_scene_falls_back_to_the_one_that_exists() {
    let mut scenes = Scenes::new(SceneSupport::Multiple);
    scenes.connected(session("a"), None);
    scenes.shown(window(1));
    scenes.shown(window(2));
    assert_eq!(scenes.refused(window(2)), Some(place(2, "a")));
}

#[test]
fn a_scene_the_system_put_to_sleep_wakes_with_its_own_window() {
    let mut scenes = two_windows();
    scenes.disconnected(&session("b"));
    assert_eq!(
        scenes.shown(window(2)),
        Some(Command::Reactivate(session("b")))
    );
    assert_eq!(scenes.connected(session("b"), None), vec![place(2, "b")]);
}

#[test]
fn closing_one_of_two_scenes_in_the_app_switcher_asks_the_app_to_close_its_window() {
    let mut scenes = two_windows();
    scenes.disconnected(&session("b"));
    assert_eq!(
        scenes.discarded(&session("b")),
        vec![Command::AskToClose(window(2))]
    );
}

#[test]
fn the_last_window_survives_its_scene_and_moves_into_the_next_one() {
    let mut scenes = Scenes::new(SceneSupport::Multiple);
    scenes.connected(session("a"), None);
    scenes.shown(window(1));
    scenes.disconnected(&session("a"));
    assert_eq!(scenes.discarded(&session("a")), Vec::new());
    assert_eq!(scenes.connected(session("b"), None), vec![place(1, "b")]);
}

#[test]
fn destroying_a_window_closes_its_scene_but_never_the_last_one() {
    let mut scenes = two_windows();
    assert_eq!(
        scenes.withdrawn(window(2)),
        Some(Command::Close(session("b")))
    );
    assert_eq!(scenes.withdrawn(window(1)), None);
    assert_eq!(scenes.shown(window(3)), Some(place(3, "a")));
}

#[test]
fn a_scene_nobody_asked_for_is_closed() {
    let mut scenes = two_windows();
    assert_eq!(
        scenes.connected(session("extra"), None),
        vec![Command::Close(session("extra"))]
    );
}
