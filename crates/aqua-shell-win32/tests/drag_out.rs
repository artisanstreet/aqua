use aqua_shell::services::ClipboardImage;
use aqua_shell_win32::drag_out::{DragContent, DragContentError};
use std::path::PathBuf;

fn translucent() -> ClipboardImage {
    ClipboardImage::new(1, 2, vec![255, 0, 0, 255, 0, 0, 255, 0]).expect("image")
}

#[test]
fn a_dragged_bitmap_is_bottom_up_bgr_over_white() {
    let DragContent::Image(image) = DragContent::image(translucent(), "dot") else {
        unreachable!("an image drag");
    };
    let bitmap = image.bitmap_over_white().expect("bitmap");
    assert_eq!(bitmap.len(), 40 + 8);
    assert_eq!(bitmap[40..44], [255, 255, 255, 255], "clear bottom row");
    assert_eq!(bitmap[44..48], [0, 0, 255, 255], "red top row");
}

#[test]
fn dragged_images_get_a_name_every_program_can_save() {
    let name = |name: &str| match DragContent::image(translucent(), name) {
        DragContent::Image(image) => image.file_name().to_owned(),
        other => unreachable!("an image drag, not {other:?}"),
    };
    assert_eq!(name("chart.png"), "chart.png");
    assert_eq!(name("Chart.PNG"), "Chart.png");
    assert_eq!(name("a/b: c?"), "a_b_ c_.png");
    assert_eq!(name("  .. "), "image.png");
    assert_eq!(name("CON"), "_CON.png");
    assert_eq!(name("nul.backup.png"), "_nul.backup.png");
    assert_eq!(name("Lpt¹"), "_Lpt¹.png");
    assert_eq!(name("COM9.png"), "_COM9.png");
    assert_eq!(name("COM10.png"), "COM10.png");
}

#[test]
fn a_long_unicode_drag_name_keeps_the_png_extension_inside_the_file_descriptor() {
    let name = format!("a{}.png", "🧭".repeat(200));
    let DragContent::Image(image) = DragContent::image(translucent(), &name) else {
        unreachable!("an image drag");
    };
    let offered = image.file_name();
    assert!(offered.encode_utf16().count() <= 255);
    let stem = offered.strip_suffix(".png").expect("PNG extension");
    assert!(name.starts_with(stem) && stem.contains('🧭'));
}

#[test]
fn drags_other_programs_cannot_use_are_refused() {
    let relative = PathBuf::from("notes.md");
    assert_eq!(
        DragContent::files(vec![relative.clone()]),
        Err(DragContentError::RelativePath { path: relative })
    );
    assert_eq!(DragContent::files(vec![]), Err(DragContentError::NoFiles));
    assert_eq!(DragContent::text(""), Err(DragContentError::NoText));
}

#[cfg(windows)]
mod native {
    use super::*;
    use aqua_protocol::{Instant, WindowId};
    use aqua_shell_win32::drag_out::{data_object, start, DragOutcome};
    use aqua_shell_win32::{now, quit, run, FileDrag, Handler, ShellEvent, Window, WindowOptions};
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Duration;
    use windows::core::{w, Interface, PCWSTR};
    use windows::Win32::Foundation::{HWND, POINTL};
    use windows::Win32::System::Com::{IDataObject, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
    use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    use windows::Win32::System::Ole::{
        IDropTarget, OleInitialize, ReleaseStgMedium, CF_UNICODETEXT, DROPEFFECT_COPY,
    };
    use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
    use windows::Win32::UI::WindowsAndMessaging::GetPropW;

    fn read(object: &IDataObject, format: u16, index: i32) -> Vec<u8> {
        let format = FORMATETC {
            cfFormat: format,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: index,
            tymed: TYMED_HGLOBAL.0 as u32,
        };
        unsafe {
            let mut medium = object.GetData(&format).expect("format offered");
            let memory = medium.u.hGlobal;
            let bytes =
                std::slice::from_raw_parts(GlobalLock(memory).cast::<u8>(), GlobalSize(memory))
                    .to_vec();
            let _ = GlobalUnlock(memory);
            ReleaseStgMedium(&mut medium);
            bytes
        }
    }

    fn registered(name: PCWSTR) -> u16 {
        unsafe { RegisterClipboardFormatW(name) as u16 }
    }

    struct Sink<F> {
        events: Rc<RefCell<Vec<ShellEvent>>>,
        finished: F,
        deadline: Instant,
    }

    impl<F: Fn(&[ShellEvent]) -> bool + 'static> Handler for Sink<F> {
        fn window_event(&mut self, _: WindowId, event: ShellEvent) {
            self.events.borrow_mut().push(event);
        }

        fn tick(&mut self, at: Instant) -> Option<Instant> {
            assert!(at < self.deadline, "drag script timed out");
            match (self.finished)(&self.events.borrow()) {
                true => {
                    quit();
                    None
                }
                false => Some(at + Duration::from_millis(5)),
            }
        }
    }

    fn run_until(finished: impl Fn(&[ShellEvent]) -> bool + 'static) -> Vec<ShellEvent> {
        let events = Rc::new(RefCell::new(Vec::new()));
        run(Sink {
            events: events.clone(),
            finished,
            deadline: now() + Duration::from_secs(20),
        })
        .expect("loop");
        events.take()
    }

    fn window() -> Window {
        Window::create(&WindowOptions {
            visible: false,
            ..Default::default()
        })
        .expect("window")
    }

    #[test]
    fn files_dragged_out_arrive_whole_in_a_window_that_accepts_files() {
        let paths = vec![
            PathBuf::from(r"C:\Aqua test\ø one.txt"),
            PathBuf::from(r"D:\two.png"),
        ];
        let window = window();
        window.enable_file_drop();
        let object =
            data_object(&DragContent::files(paths.clone()).expect("files")).expect("data object");
        let target: IDropTarget = unsafe {
            let raw = GetPropW(
                HWND(window.raw_hwnd() as *mut _),
                w!("OleDropTargetInterface"),
            )
            .0;
            IDropTarget::from_raw_borrowed(&raw)
                .expect("drop target")
                .clone()
        };
        let mut effect = DROPEFFECT_COPY;
        unsafe {
            target.DragEnter(
                &object,
                MODIFIERKEYS_FLAGS(1),
                POINTL::default(),
                &mut effect,
            )
        }
        .expect("enter");
        let events = run_until(|events| {
            events
                .iter()
                .any(|event| matches!(event, ShellEvent::FileDrag(_)))
        });
        assert_eq!(effect, DROPEFFECT_COPY);
        assert!(events.iter().any(|event| matches!(
            event,
            ShellEvent::FileDrag(FileDrag::Enter { paths: seen, .. }) if *seen == paths
        )));
        window.destroy();
    }

    #[test]
    fn text_and_images_are_offered_in_the_formats_other_programs_read() {
        unsafe { OleInitialize(None) }.expect("ole");
        let text = data_object(&DragContent::text("smørrebrød").expect("text")).expect("object");
        let expected: Vec<u8> = "smørrebrød\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert!(read(&text, CF_UNICODETEXT.0, -1).starts_with(&expected));

        let image = data_object(&DragContent::image(translucent(), "dot")).expect("object");
        let png = read(&image, registered(w!("PNG")), -1);
        let file = read(&image, registered(w!("FileContents")), 0);
        assert!(png.starts_with(b"\x89PNG"));
        assert_eq!(png, file);
        let descriptor = read(&image, registered(w!("FileGroupDescriptorW")), -1);
        let name: Vec<u8> = "dot.png\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(descriptor[..4], 1u32.to_le_bytes());
        assert!(descriptor[76..].starts_with(&name));
    }

    #[test]
    fn a_drag_requested_after_the_button_was_released_drops_nothing() {
        let window = window();
        let outcome = Rc::new(RefCell::new(None));
        let (done, seen) = (outcome.clone(), outcome.clone());
        start(
            window.id(),
            DragContent::text("late").expect("text"),
            Box::new(move |result| *done.borrow_mut() = Some(result.expect("drag"))),
        );
        run_until(move |_| seen.borrow().is_some());
        assert_eq!(*outcome.borrow(), Some(DragOutcome::Cancelled));
        window.destroy();
    }
}
