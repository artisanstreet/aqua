#[cfg(target_os = "macos")]
mod support;

fn main() {
    #[cfg(target_os = "macos")]
    support::main(&cases::ALL);
    #[cfg(not(target_os = "macos"))]
    println!("drag: skipped; requires macOS");
}

#[cfg(target_os = "macos")]
mod cases {
    use super::support::{self, case, script, stage, Case, Entry, Stage};
    use aqua_core::InputEvent;
    use aqua_shell_appkit::drag_out::{begin, Content, DragError, Outcome};
    use aqua_shell_appkit::testing::drag::dragged;
    use aqua_shell_appkit::testing::inject::{Button, Motion};
    use aqua_shell_appkit::testing::{self, post};
    use aqua_shell_appkit::{FileDrag, ShellEvent, Window, WindowOptions};
    use std::cell::Cell;
    use std::path::PathBuf;
    use std::rc::Rc;
    use std::time::Duration;

    pub const ALL: [Case; 4] = [
        case("files_dragged_out_arrive_where_they_are_dropped", files),
        case("text_dropped_nowhere_reports_a_cancelled_drag", text),
        case("a_dragged_image_offers_its_png", image),
        case("a_drag_that_cannot_start_says_why", refused),
    ];

    const LIMIT: Duration = Duration::from_secs(20);
    const START: (f64, f64) = (60.0, 60.0);

    fn window(title: &str, x: i32) -> Window {
        Window::create(&WindowOptions {
            position: Some((x, 300)),
            ..support::options(title, (240.0, 200.0))
        })
        .expect("window")
    }

    fn drag(
        from: Window,
        content: Content,
        path: &[(f64, f64)],
    ) -> (
        Vec<Entry>,
        Option<Outcome>,
        Option<Vec<u8>>,
        Option<Vec<u8>>,
    ) {
        let outcome = Rc::new(Cell::new(None));
        let (report, ended) = (outcome.clone(), outcome.clone());
        let mut content = Some(content);
        let at = |motion, to| move || post::mouse(from, Button::Left, motion, to, 1);
        let last = *path.last().expect("the drag goes somewhere");
        let mut stages: Vec<Stage> = vec![
            stage("activate", testing::activate, move |_| from.is_foreground()),
            stage("hover", at(Motion::Moved, START), |cx| {
                cx.elapsed() > Duration::from_millis(150)
            }),
            stage("press", at(Motion::Down, START), |cx| {
                cx.saw(|event| matches!(event, ShellEvent::Input(InputEvent::PointerDown(..))))
            }),
            stage(
                "begin",
                move || {
                    let report = report.clone();
                    let content = content.take().expect("the drag begins once");
                    begin(content, move |outcome| report.set(Some(outcome)))
                        .expect("a held press starts a drag");
                    assert!(matches!(
                        begin(Content::Text("second".into()), |_| ()),
                        Err(DragError::AlreadyDragging)
                    ));
                },
                |cx| {
                    cx.saw(|event| {
                        matches!(
                            event,
                            ShellEvent::Input(InputEvent::PointerCancel { contact: 0 })
                        )
                    })
                },
            ),
        ];
        stages.extend(path.iter().map(|to| {
            stage("move", at(Motion::Dragged, *to), |cx| {
                cx.elapsed() > Duration::from_millis(150)
            })
        }));
        stages.push(stage("release", at(Motion::Up, last), move |_| {
            ended.get().is_some()
        }));
        let log = script(LIMIT, stages);
        (
            log,
            outcome.get(),
            dragged("public.utf8-plain-text"),
            dragged("public.png"),
        )
    }

    fn files() {
        if !support::posting() {
            return;
        }
        let folder = std::env::temp_dir().join(format!("aqua drag {}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("a folder to drag from");
        let paths: Vec<PathBuf> = ["one.txt", "two.txt"]
            .map(|name| folder.join(name))
            .to_vec();
        for path in &paths {
            std::fs::write(path, "dragged").expect("a file to drag");
        }
        let target = window("target", 1000);
        let source = window("source", 400);
        target.set_position(400 + (300.0 * source.scale()).round() as i32, 300);
        target.enable_file_drop();
        let (log, outcome, ..) = drag(
            source,
            Content::Files(paths.clone()),
            &[(90.0, 70.0), (320.0, 90.0), (380.0, 90.0), (390.0, 95.0)],
        );
        std::fs::remove_dir_all(&folder).expect("the dragged files can be removed");
        let dropped: Vec<PathBuf> = log
            .into_iter()
            .filter(|(id, ..)| *id == target.id())
            .find_map(|(_, event, _)| match event {
                ShellEvent::FileDrag(FileDrag::Drop { paths, .. }) => Some(paths),
                _ => None,
            })
            .expect("the target window receives the files");
        let names = |paths: &[PathBuf]| -> Vec<_> {
            paths
                .iter()
                .map(|path| path.file_name().expect("a file").to_owned())
                .collect()
        };
        assert_eq!(names(&dropped), names(&paths));
        assert_eq!(outcome, Some(Outcome::Copied));
    }

    fn text() {
        if !support::posting() {
            return;
        }
        let (_, outcome, text, _) = drag(
            window("text", 400),
            Content::Text("dragged caf\u{e9}".into()),
            &[(70.0, 70.0), (90.0, 90.0)],
        );
        assert_eq!(text, Some("dragged caf\u{e9}".as_bytes().to_vec()));
        assert_eq!(outcome, Some(Outcome::Cancelled));
    }

    fn png() -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(8, 8, image::Rgba([200, 40, 40, 255]))
            .write_to(&mut bytes, image::ImageFormat::Png)
            .expect("a PNG to drag");
        bytes.into_inner()
    }

    fn image() {
        if !support::posting() {
            return;
        }
        let png = png();
        let (_, _, _, offered) = drag(
            window("image", 400),
            Content::PngImage(png.clone()),
            &[(70.0, 70.0), (90.0, 90.0)],
        );
        assert_eq!(offered, Some(png));
    }

    fn refused() {
        if !support::posting() {
            return;
        }
        let source = window("refused", 400);
        let missing = PathBuf::from("/aqua/no such file");
        assert!(matches!(
            begin(Content::Text("text".into()), |_| ()),
            Err(DragError::NoPress)
        ));
        script(
            LIMIT,
            vec![
                stage("activate", testing::activate, move |_| {
                    source.is_foreground() && testing::is_active()
                }),
                stage(
                    "hover",
                    move || post::mouse(source, Button::Left, Motion::Moved, START, 1),
                    |cx| {
                        cx.saw(|event| {
                            matches!(event, ShellEvent::Input(InputEvent::PointerMove(..)))
                        })
                    },
                ),
                stage(
                    "press",
                    move || post::mouse(source, Button::Left, Motion::Down, START, 1),
                    |cx| {
                        cx.saw(|event| {
                            matches!(event, ShellEvent::Input(InputEvent::PointerDown(..)))
                        })
                    },
                ),
                stage(
                    "refuse",
                    move || {
                        assert!(matches!(
                            begin(Content::Files(Vec::new()), |_| ()),
                            Err(DragError::Empty)
                        ));
                        assert!(matches!(
                            begin(Content::Files(vec![missing.clone()]), |_| ()),
                            Err(DragError::File { path, source })
                                if path == missing && source.kind() == std::io::ErrorKind::NotFound
                        ));
                        assert!(matches!(
                            begin(Content::Files(vec!["relative".into()]), |_| ()),
                            Err(DragError::InvalidPath(_))
                        ));
                        assert!(matches!(
                            begin(Content::PngImage(b"not a png".to_vec()), |_| ()),
                            Err(DragError::UnreadableImage)
                        ));
                        post::mouse(source, Button::Left, Motion::Up, START, 1);
                    },
                    |cx| {
                        cx.saw(|event| {
                            matches!(event, ShellEvent::Input(InputEvent::PointerUp(..)))
                        })
                    },
                ),
            ],
        );
    }
}
