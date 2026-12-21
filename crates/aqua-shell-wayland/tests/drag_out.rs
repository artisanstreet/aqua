#![cfg(target_os = "linux")]

mod support;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use aqua_core::{InputEvent, Point};
use aqua_shell::services::DroppedContent;
use aqua_shell_wayland::drag_out::{
    start, ClipboardImage, DragContent, DragContentError, DragError, DragOutcome,
};
use aqua_shell_wayland::testing::{Options, VirtualPointer};
use aqua_shell_wayland::{FileDrag, ShellEvent, Window};
use support::{drive, mapped, options, Flow};

const ORIGIN: &str = "com.aqua.test.origin";
const TARGET: &str = "com.aqua.test.target";
const TICK: Duration = Duration::from_millis(10);

fn transfer(content: DragContent, accept: bool) -> Option<(Vec<ShellEvent>, DragOutcome)> {
    let compositor = support::compositor()?;
    let pointer = VirtualPointer::new(&compositor).unwrap();
    let origin = Window::create(&options(ORIGIN, (400.0, 300.0))).unwrap();
    let target = Window::create(&options(TARGET, (400.0, 300.0))).unwrap();
    if accept {
        target.enable_file_drop();
    }
    let result = Rc::new(RefCell::new(None));
    let reported = result.clone();
    let mut phase = 0;
    let mut content = Some(content);
    let log = drive(&[origin, target], Duration::from_secs(12), move |context| {
        let (Some(from), Some(to)) = (mapped(&compositor, ORIGIN), mapped(&compositor, TARGET))
        else {
            return Flow::Wait(TICK);
        };
        let in_origin = |event: &ShellEvent| {
            context
                .log
                .iter()
                .any(|(window, item, _)| *window == origin.id() && item == event)
        };
        phase = match phase {
            0 if origin.logical_size() == (from.width as u32, from.height as u32)
                && target.logical_size() == (to.width as u32, to.height as u32) =>
            {
                pointer
                    .move_to((from.x + 80) as u32, (from.y + 100) as u32)
                    .unwrap();
                1
            }
            1 if in_origin(&ShellEvent::PointerEntered) => {
                pointer.press(VirtualPointer::LEFT).unwrap();
                2
            }
            2 if context
                .saw(|event| matches!(event, ShellEvent::Input(InputEvent::PointerDown(..)))) =>
            {
                let reported = reported.clone();
                start(
                    origin.id(),
                    content.take().unwrap(),
                    Box::new(move |outcome| {
                        assert_eq!(Window::find(origin.id()), Some(origin));
                        assert!(reported.borrow_mut().replace(outcome.unwrap()).is_none());
                    }),
                );
                3
            }
            3 if in_origin(&ShellEvent::PointerLeft) => {
                pointer
                    .move_to((to.x + 70) as u32, (to.y + 80) as u32)
                    .unwrap();
                4
            }
            4 => {
                pointer
                    .move_to((to.x + 90) as u32, (to.y + 120) as u32)
                    .unwrap();
                5
            }
            5 => {
                pointer.release(VirtualPointer::LEFT).unwrap();
                6
            }
            6 if reported.borrow().is_some() => return Flow::Done,
            phase => phase,
        };
        Flow::Wait(TICK)
    });
    let drops = log
        .into_iter()
        .filter(|(window, event, _)| {
            *window == target.id()
                && matches!(
                    event,
                    ShellEvent::FileDrag(FileDrag::Drop { .. }) | ShellEvent::ContentDropped { .. }
                )
        })
        .map(|(_, event, _)| event)
        .collect();
    let outcome = result.borrow_mut().take().unwrap();
    Some((drops, outcome))
}

#[test]
fn dragging_text_between_windows_preserves_unicode_and_the_final_position() {
    let text = "Skisse 🎨\n".repeat(16_384);
    let Some((drops, outcome)) = transfer(DragContent::text(text.clone()).unwrap(), true) else {
        return;
    };
    assert_eq!(outcome, DragOutcome::Copied);
    assert_eq!(
        drops,
        vec![ShellEvent::ContentDropped {
            content: DroppedContent::Text(text),
            position: Point::new(90.0, 120.0)
        }]
    );
}

#[test]
fn dragging_pixels_between_windows_preserves_alpha() {
    let pixels = ClipboardImage::new(2, 1, vec![40, 60, 80, 0, 255, 100, 5, 127]).unwrap();
    let Some((drops, outcome)) = transfer(DragContent::image(pixels.clone(), "art.png"), true)
    else {
        return;
    };
    assert_eq!(outcome, DragOutcome::Copied);
    assert_eq!(
        drops,
        vec![ShellEvent::ContentDropped {
            content: DroppedContent::Image(pixels),
            position: Point::new(90.0, 120.0)
        }]
    );
}

#[test]
fn dragging_files_between_windows_preserves_the_paths() {
    let paths = vec![
        PathBuf::from("/tmp/forhåndsvisning #1.png"),
        PathBuf::from("/tmp/100%.txt"),
    ];
    let Some((drops, outcome)) = transfer(DragContent::files(paths.clone()).unwrap(), true) else {
        return;
    };
    assert_eq!(outcome, DragOutcome::Copied);
    assert_eq!(
        drops,
        vec![ShellEvent::FileDrag(FileDrag::Drop {
            paths,
            position: Point::new(90.0, 120.0)
        })]
    );
}

#[test]
fn a_destination_that_refuses_the_offer_cancels_the_drag() {
    let Some((drops, outcome)) = transfer(DragContent::text("unwanted").unwrap(), false) else {
        return;
    };
    assert_eq!(outcome, DragOutcome::Cancelled);
    assert!(drops.is_empty());
}

#[test]
fn invalid_filenames_are_rejected_without_losing_other_files() {
    assert!(matches!(
        DragContent::files(vec![PathBuf::from("/tmp/a"), PathBuf::from("relative")]),
        Err(DragContentError::RelativePath { .. })
    ));
    assert!(matches!(
        DragContent::files(vec![PathBuf::from("/tmp/a"), PathBuf::from("/tmp/b\0c")]),
        Err(DragContentError::InvalidPath { index: 1 })
    ));
}

#[test]
fn a_missing_data_device_reports_unsupported_to_the_application() {
    let Some(_compositor) = support::compositor_with(Options {
        hidden_globals: vec!["wl_data_device_manager".into()],
        ..Options::default()
    }) else {
        return;
    };
    let window = Window::create(&options(ORIGIN, (400.0, 300.0))).unwrap();
    let received = Rc::new(RefCell::new(false));
    let result = received.clone();
    start(
        window.id(),
        DragContent::text("unavailable").unwrap(),
        Box::new(move |outcome| {
            assert!(
                matches!(outcome, Err(DragError::Unsupported { window: id }) if id == window.id())
            );
            assert_eq!(Window::find(window.id()), Some(window));
            *result.borrow_mut() = true;
        }),
    );
    drive(&[window], Duration::from_secs(10), move |_| {
        if *received.borrow() {
            Flow::Done
        } else {
            Flow::Wait(TICK)
        }
    });
}

#[test]
fn a_drag_cannot_reuse_a_released_pointer_press() {
    let Some(compositor) = support::compositor() else {
        return;
    };
    let pointer = VirtualPointer::new(&compositor).unwrap();
    let window = Window::create(&options(ORIGIN, (400.0, 300.0))).unwrap();
    let failed = Rc::new(RefCell::new(false));
    let result = failed.clone();
    let mut phase = 0;
    drive(&[window], Duration::from_secs(10), move |context| {
        let Some(rect) = mapped(&compositor, ORIGIN) else {
            return Flow::Wait(TICK);
        };
        phase = match phase {
            0 => {
                pointer
                    .move_to((rect.x + 100) as u32, (rect.y + 100) as u32)
                    .unwrap();
                1
            }
            1 if context.saw(|event| *event == ShellEvent::PointerEntered) => {
                pointer.press(VirtualPointer::LEFT).unwrap();
                pointer.release(VirtualPointer::LEFT).unwrap();
                2
            }
            2 if context
                .saw(|event| matches!(event, ShellEvent::Input(InputEvent::PointerUp(..)))) =>
            {
                let result = result.clone();
                start(
                    window.id(),
                    DragContent::text("too late").unwrap(),
                    Box::new(move |outcome| {
                        assert!(matches!(outcome, Err(DragError::NoGrab { .. })));
                        *result.borrow_mut() = true;
                    }),
                );
                3
            }
            3 if *result.borrow() => return Flow::Done,
            phase => phase,
        };
        Flow::Wait(TICK)
    });
    assert!(*failed.borrow());
}
