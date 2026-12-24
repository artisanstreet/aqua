#![cfg(windows)]

use aqua_core::InputEvent;
use aqua_protocol::{Instant, WindowId, WindowMaterial};
use aqua_shell_win32::{
    now, quit, run, set_message_hook, FileDrag, Handler, MessageHook, RawMessage, ShellEvent,
    Window, WindowOptions,
};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;
use windows::core::{implement, w, Interface, Ref, PCWSTR};
use windows::Win32::Foundation::{DV_E_FORMATETC, E_NOTIMPL};
use windows::Win32::Foundation::{HWND, LPARAM, POINTL, RECT, WPARAM};
use windows::Win32::System::Com::{
    IAdviseSink, IDataObject, IDataObject_Impl, IEnumFORMATETC, IEnumSTATDATA, FORMATETC, STGMEDIUM,
};
use windows::Win32::System::Ole::{IDropTarget, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::WindowsAndMessaging::{
    GetPropW, GetWindowRect, PostMessageW, SendMessageW, WM_APP, WM_DPICHANGED, WM_POINTERDOWN,
    WM_POINTERUPDATE,
};

type Log = Rc<RefCell<Vec<(WindowId, ShellEvent)>>>;
type Step = Box<dyn FnMut(&Log) -> bool>;

struct Script {
    log: Log,
    steps: std::vec::IntoIter<Step>,
    current: Option<Step>,
    deadline: Instant,
}

impl Handler for Script {
    fn window_event(&mut self, id: WindowId, event: ShellEvent) {
        if event == ShellEvent::CloseRequested {
            CLOSE_REQUESTS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        self.log.borrow_mut().push((id, event));
    }

    fn tick(&mut self, at: Instant) -> Option<Instant> {
        assert!(at < self.deadline, "script timed out");
        loop {
            let step = match self.current.as_mut() {
                Some(step) => step,
                None => match self.steps.next() {
                    Some(next) => self.current.insert(next),
                    None => {
                        quit();
                        return None;
                    }
                },
            };
            match step(&self.log) {
                true => self.current = None,
                false => return Some(at + Duration::from_millis(5)),
            }
        }
    }
}

static DRAG_SESSION: std::sync::Mutex<()> = std::sync::Mutex::new(());
static CLOSE_REQUESTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn drive(log: Log, steps: Vec<Step>) {
    let script = Script {
        log,
        steps: steps.into_iter(),
        current: None,
        deadline: now() + Duration::from_secs(20),
    };
    run(script).expect("loop");
}

fn hidden() -> WindowOptions {
    WindowOptions {
        title: "aqua-shell-test".into(),
        logical_size: (320.0, 200.0),
        visible: false,
        ..Default::default()
    }
}

fn hwnd(window: Window) -> HWND {
    HWND(window.raw_hwnd() as *mut _)
}

fn events_of(log: &Log) -> Vec<ShellEvent> {
    log.borrow().iter().map(|(_, e)| e.clone()).collect()
}

#[test]
fn runtime_dpi_change_updates_scale_regions_and_size() {
    let log: Log = Default::default();
    let window = Window::create(&hidden()).expect("window");
    let before = window.inner_size();
    let before_scale = window.scale();
    let target_dpi = 192u32;
    let target_scale = f64::from(target_dpi) / 96.0;
    let suggested = RECT {
        left: 100,
        top: 100,
        right: 100 + (before.0 as f64 / before_scale * target_scale) as i32 + 16,
        bottom: 100 + (before.1 as f64 / before_scale * target_scale) as i32 + 39,
    };
    let sent = Box::new(RefCell::new(false));
    let probe = log.clone();
    drive(
        log.clone(),
        vec![
            Box::new(move |_| {
                let mut sent = sent.borrow_mut();
                if !*sent {
                    *sent = true;
                    unsafe {
                        SendMessageW(
                            hwnd(window),
                            WM_DPICHANGED,
                            Some(WPARAM(target_dpi as usize | ((target_dpi as usize) << 16))),
                            Some(LPARAM(&suggested as *const RECT as isize)),
                        )
                    };
                }
                true
            }),
            Box::new(move |_| {
                let log = probe.borrow();
                let at = log.iter().position(|(_, e)| {
                    *e == ShellEvent::ScaleChanged {
                        scale: target_scale,
                    }
                });
                at.is_some_and(|at| {
                    log[at..]
                        .iter()
                        .any(|(_, e)| matches!(e, ShellEvent::Resized { .. }))
                })
            }),
        ],
    );
    let events = events_of(&log);
    let scale_at = events
        .iter()
        .position(|e| {
            *e == ShellEvent::ScaleChanged {
                scale: target_scale,
            }
        })
        .expect("scale event");
    let resize_after = events[scale_at..]
        .iter()
        .any(|e| matches!(e, ShellEvent::Resized { .. }));
    assert!(resize_after, "resize must follow the scale change");
    let (w, h) = window.inner_size();
    assert!(w > before.0 && h > before.1, "{:?} -> {:?}", before, (w, h));
    window.destroy();
}

#[test]
fn a_dpi_change_that_keeps_the_pixel_size_still_reports_the_size() {
    let log: Log = Default::default();
    let window = Window::create(&hidden()).expect("window");
    let (width, height) = window.inner_size();
    let mut outer = RECT::default();
    unsafe { GetWindowRect(hwnd(window), &mut outer) }.expect("window bounds");
    let (dpi, scale) = match window.scale() {
        2.0 => (120u32, 1.25),
        _ => (192u32, 2.0),
    };
    let mut sent = false;
    let probe = log.clone();
    let resized = move |log: &Log| {
        log.borrow()
            .iter()
            .skip_while(|(_, event)| *event != ShellEvent::ScaleChanged { scale })
            .any(|(_, event)| *event == ShellEvent::Resized { width, height })
    };
    drive(
        log,
        vec![Box::new(move |_| {
            if !std::mem::replace(&mut sent, true) {
                unsafe {
                    SendMessageW(
                        hwnd(window),
                        WM_DPICHANGED,
                        Some(WPARAM(dpi as usize | ((dpi as usize) << 16))),
                        Some(LPARAM(&outer as *const RECT as isize)),
                    )
                };
            }
            resized(&probe)
        })],
    );
    window.destroy();
}

struct Pump {
    seen: Rc<RefCell<Vec<u32>>>,
    swallow: u32,
    reply: u32,
}

impl MessageHook for Pump {
    fn pre_translate(&mut self, message: &RawMessage) -> bool {
        self.seen.borrow_mut().push(message.message);
        message.message == self.swallow
    }

    fn window_message(&mut self, message: &RawMessage) -> Option<isize> {
        (message.message == self.reply).then_some(77)
    }
}

#[test]
fn message_hook_sees_every_message_before_translation_and_can_answer_for_windows() {
    let window = Window::create(&hidden()).expect("window");
    let seen = Rc::new(RefCell::new(Vec::new()));
    let swallowed = WM_APP + 40;
    let answered = WM_APP + 41;
    set_message_hook(Pump {
        seen: seen.clone(),
        swallow: swallowed,
        reply: answered,
    });
    let answer = Rc::new(RefCell::new(None));
    let slot = answer.clone();
    let posted = Rc::new(RefCell::new(false));
    drive(
        Default::default(),
        vec![
            Box::new(move |_| {
                if !*posted.borrow() {
                    *posted.borrow_mut() = true;
                    unsafe {
                        let _ = PostMessageW(Some(hwnd(window)), swallowed, WPARAM(0), LPARAM(0));
                        let _ = PostMessageW(Some(hwnd(window)), answered, WPARAM(0), LPARAM(0));
                    }
                }
                true
            }),
            Box::new(move |_| {
                let result = unsafe { SendMessageW(hwnd(window), answered, None, None) };
                *slot.borrow_mut() = Some(result.0);
                true
            }),
            Box::new({
                let seen = seen.clone();
                move |_| seen.borrow().contains(&swallowed) && seen.borrow().contains(&answered)
            }),
        ],
    );
    assert_eq!(*answer.borrow(), Some(77));
    window.destroy();
}

#[test]
fn bogus_pointer_ids_fall_through_without_input_events() {
    let log: Log = Default::default();
    let window = Window::create(&hidden()).expect("window");
    let sent = Rc::new(RefCell::new(false));
    drive(
        log.clone(),
        vec![Box::new(move |_| {
            if !*sent.borrow() {
                *sent.borrow_mut() = true;
                unsafe {
                    SendMessageW(hwnd(window), WM_POINTERDOWN, Some(WPARAM(0xFFF0)), None);
                    SendMessageW(hwnd(window), WM_POINTERUPDATE, Some(WPARAM(0xFFF0)), None);
                }
            }
            true
        })],
    );
    assert!(
        !events_of(&log).iter().any(|e| matches!(
            e,
            ShellEvent::Input(InputEvent::PointerDown(..) | InputEvent::PointerMove(..))
        )),
        "{:?}",
        events_of(&log)
    );
    window.destroy();
}

fn file_data_object(path: &std::path::Path) -> IDataObject {
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows::Win32::UI::Shell::{
        BHID_DataObject, SHCreateShellItemArrayFromIDLists, SHParseDisplayName,
    };
    let wide: Vec<u16> = path
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
    unsafe { SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut pidl, 0, None) }.expect("pidl");
    let items =
        unsafe { SHCreateShellItemArrayFromIDLists(&[pidl as *const ITEMIDLIST]) }.expect("items");
    unsafe { items.BindToHandler(None, &BHID_DataObject) }.expect("data")
}

#[test]
fn file_drag_and_drop_reaches_the_handler_in_logical_coordinates() {
    let _drag = DRAG_SESSION
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let log: Log = Default::default();
    let window = Window::create(&hidden()).expect("window");
    window.enable_file_drop();
    let scale = window.scale();
    let exe = std::env::temp_dir().join("aqua-shell-drop-probe.txt");
    std::fs::write(&exe, b"probe").expect("probe file");
    let object = file_data_object(&exe);
    let raw = unsafe { GetPropW(hwnd(window), w!("OleDropTargetInterface")) };
    assert!(!raw.0.is_null(), "no drop target registered");
    let target: IDropTarget = unsafe { IDropTarget::from_raw_borrowed(&raw.0) }
        .expect("target")
        .clone();
    let (left, top, _, _) = window.outer_rect();
    let origin = {
        let mut p = windows::Win32::Foundation::POINT::default();
        let _ = unsafe { windows::Win32::Graphics::Gdi::ClientToScreen(hwnd(window), &mut p) };
        p
    };
    let _ = (left, top);
    let at = POINTL {
        x: origin.x + (100.0 * scale) as i32,
        y: origin.y + (50.0 * scale) as i32,
    };
    let done = Rc::new(RefCell::new(false));
    drive(
        log.clone(),
        vec![
            Box::new({
                let target = target.clone();
                let object = object.clone();
                let done = done.clone();
                move |_| {
                    if *done.borrow() {
                        return true;
                    }
                    *done.borrow_mut() = true;
                    let mut effect = DROPEFFECT(0);
                    unsafe {
                        target
                            .DragEnter(&object, MODIFIERKEYS_FLAGS(0), at, &mut effect)
                            .expect("enter");
                        assert_eq!(effect, DROPEFFECT_COPY);
                        target
                            .DragOver(MODIFIERKEYS_FLAGS(0), at, &mut effect)
                            .expect("over");
                        target
                            .Drop(&object, MODIFIERKEYS_FLAGS(0), at, &mut effect)
                            .expect("drop");
                    }
                    true
                }
            }),
            Box::new({
                let log = log.clone();
                move |_| {
                    log.borrow()
                        .iter()
                        .any(|(_, e)| matches!(e, ShellEvent::FileDrag(FileDrag::Drop { .. })))
                }
            }),
        ],
    );
    let drags: Vec<FileDrag> = events_of(&log)
        .into_iter()
        .filter_map(|e| match e {
            ShellEvent::FileDrag(d) => Some(d),
            _ => None,
        })
        .collect();
    assert!(matches!(drags[0], FileDrag::Enter { .. }), "{drags:?}");
    assert!(matches!(drags[1], FileDrag::Over { .. }));
    match (&drags[0], &drags[2]) {
        (
            FileDrag::Enter {
                paths: entered,
                position,
            },
            FileDrag::Drop {
                paths: dropped,
                position: end,
            },
        ) => {
            assert_eq!(entered.len(), 1);
            assert_eq!(
                entered[0].file_name().map(|n| n.to_ascii_lowercase()),
                exe.file_name().map(|n| n.to_ascii_lowercase())
            );
            assert_eq!(entered, dropped);
            assert!(
                (position.x - 100.0).abs() < 1.0 && (position.y - 50.0).abs() < 1.0,
                "{position:?}"
            );
            assert_eq!(position, end);
        }
        other => panic!("{other:?}"),
    }
    window.destroy();
}

#[test]
fn composition_swapchain_attaches_to_an_alpha_window_with_a_backdrop() {
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
    };
    use windows::Win32::Graphics::Dxgi::{
        IDXGIDevice, IDXGIFactory2, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
        DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT,
    };
    let window = Window::create(&WindowOptions {
        alpha_surface: true,
        material: WindowMaterial::Mica,
        dark: true,
        ..hidden()
    })
    .expect("window");
    assert!(window.has_alpha_surface());
    let mut device: Option<ID3D11Device> = None;
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            Default::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )
    }
    .expect("d3d11");
    let device = device.expect("device");
    let dxgi: IDXGIDevice = device.cast().expect("dxgi");
    let factory: IDXGIFactory2 = unsafe {
        dxgi.GetAdapter()
            .expect("adapter")
            .GetParent()
            .expect("factory")
    };
    let (width, height) = window.inner_size();
    let desc = DXGI_SWAP_CHAIN_DESC1 {
        Width: width,
        Height: height,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 2,
        Scaling: DXGI_SCALING_STRETCH,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
        AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
        ..Default::default()
    };
    let chain =
        unsafe { factory.CreateSwapChainForComposition(&device, &desc, None) }.expect("swapchain");
    unsafe { chain.Present(0, Default::default()) }
        .ok()
        .expect("present");
    let surface: windows::core::IUnknown = chain.cast().expect("unknown");
    window.attach_composition_surface(&surface).expect("attach");
    window
        .attach_composition_surface(&surface)
        .expect("attach again");
    let outcome = window.set_material(WindowMaterial::Mica);
    assert!(
        matches!(outcome.active, WindowMaterial::Mica | WindowMaterial::Solid),
        "{outcome:?}"
    );
    window.destroy();
}

#[implement(IDataObject)]
struct TextOnly;

impl IDataObject_Impl for TextOnly_Impl {
    fn GetData(&self, _: *const FORMATETC) -> windows::core::Result<STGMEDIUM> {
        Err(DV_E_FORMATETC.into())
    }
    fn GetDataHere(&self, _: *const FORMATETC, _: *mut STGMEDIUM) -> windows::core::Result<()> {
        Err(DV_E_FORMATETC.into())
    }
    fn QueryGetData(&self, _: *const FORMATETC) -> windows::core::HRESULT {
        DV_E_FORMATETC
    }
    fn GetCanonicalFormatEtc(
        &self,
        _: *const FORMATETC,
        _: *mut FORMATETC,
    ) -> windows::core::HRESULT {
        DV_E_FORMATETC
    }
    fn SetData(
        &self,
        _: *const FORMATETC,
        _: *const STGMEDIUM,
        _: windows::core::BOOL,
    ) -> windows::core::Result<()> {
        Err(DV_E_FORMATETC.into())
    }
    fn EnumFormatEtc(&self, _: u32) -> windows::core::Result<IEnumFORMATETC> {
        Err(E_NOTIMPL.into())
    }
    fn DAdvise(
        &self,
        _: *const FORMATETC,
        _: u32,
        _: Ref<IAdviseSink>,
    ) -> windows::core::Result<u32> {
        Err(E_NOTIMPL.into())
    }
    fn DUnadvise(&self, _: u32) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn EnumDAdvise(&self) -> windows::core::Result<IEnumSTATDATA> {
        Err(E_NOTIMPL.into())
    }
}

fn drop_target_of(window: Window) -> IDropTarget {
    window.enable_file_drop();
    let raw = unsafe { GetPropW(hwnd(window), w!("OleDropTargetInterface")) };
    unsafe { IDropTarget::from_raw_borrowed(&raw.0) }
        .expect("drop target registered")
        .clone()
}

fn drags_of(log: &Log) -> Vec<FileDrag> {
    events_of(log)
        .into_iter()
        .filter_map(|e| match e {
            ShellEvent::FileDrag(d) => Some(d),
            _ => None,
        })
        .collect()
}

fn run_once(log: &Log, body: impl FnOnce() + 'static) {
    let body = RefCell::new(Some(body));
    drive(
        log.clone(),
        vec![
            Box::new(move |_| {
                if let Some(body) = body.borrow_mut().take() {
                    body();
                }
                true
            }),
            Box::new(|log| {
                log.borrow()
                    .iter()
                    .any(|(_, e)| matches!(e, ShellEvent::FileDrag(FileDrag::Leave)))
            }),
        ],
    );
}

fn client_origin(window: Window) -> windows::Win32::Foundation::POINT {
    let mut p = windows::Win32::Foundation::POINT::default();
    let _ = unsafe { windows::Win32::Graphics::Gdi::ClientToScreen(hwnd(window), &mut p) };
    p
}

#[test]
fn dragging_a_non_file_object_is_refused_and_emits_no_file_events() {
    let _drag = DRAG_SESSION
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let log: Log = Default::default();
    let window = Window::create(&hidden()).expect("window");
    let target = drop_target_of(window);
    let object: IDataObject = TextOnly.into();
    let at = POINTL {
        x: client_origin(window).x + 10,
        y: client_origin(window).y + 10,
    };
    let effects = Rc::new(RefCell::new(Vec::new()));
    let seen = effects.clone();
    run_once(&log, move || unsafe {
        let mut effect = DROPEFFECT_COPY;
        target
            .DragEnter(&object, MODIFIERKEYS_FLAGS(0), at, &mut effect)
            .expect("enter");
        seen.borrow_mut().push(effect);
        let mut effect = DROPEFFECT_COPY;
        target
            .Drop(&object, MODIFIERKEYS_FLAGS(0), at, &mut effect)
            .expect("drop");
        seen.borrow_mut().push(effect);
    });
    assert_eq!(*effects.borrow(), vec![DROPEFFECT_NONE, DROPEFFECT_NONE]);
    assert_eq!(drags_of(&log), vec![FileDrag::Leave]);
    window.destroy();
}

#[test]
fn leaving_a_file_drag_reports_leave_after_enter_and_never_a_drop() {
    let _drag = DRAG_SESSION
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let log: Log = Default::default();
    let window = Window::create(&hidden()).expect("window");
    let target = drop_target_of(window);
    let path = std::env::temp_dir().join("aqua-shell-drop-leave.txt");
    std::fs::write(&path, b"x").expect("probe file");
    let object = file_data_object(&path);
    let origin = client_origin(window);
    let at = POINTL {
        x: origin.x + 5,
        y: origin.y + 5,
    };
    run_once(&log, move || unsafe {
        let mut effect = DROPEFFECT(0);
        target
            .DragEnter(&object, MODIFIERKEYS_FLAGS(0), at, &mut effect)
            .expect("enter");
        target.DragLeave().expect("leave");
    });
    let drags = drags_of(&log);
    assert!(
        matches!(drags.as_slice(), [FileDrag::Enter { paths, .. }, FileDrag::Leave] if paths.len() == 1),
        "{drags:?}"
    );
    window.destroy();
}

#[test]
fn a_file_drag_handed_from_one_window_to_another_is_attributed_to_each_window() {
    let _drag = DRAG_SESSION
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let log: Log = Default::default();
    let source = Window::create(&hidden()).expect("source window");
    let sink = Window::create(&hidden()).expect("sink window");
    let source_target = drop_target_of(source);
    let sink_target = drop_target_of(sink);
    let (source_id, sink_id) = (source.id(), sink.id());
    let path = std::env::temp_dir().join("aqua-shell-drag-between.txt");
    std::fs::write(&path, b"x").expect("probe file");
    let object = file_data_object(&path);
    let at_source = POINTL {
        x: client_origin(source).x + 12,
        y: client_origin(source).y + 12,
    };
    let at_sink = POINTL {
        x: client_origin(sink).x + 40,
        y: client_origin(sink).y + 30,
    };
    let body = RefCell::new(Some(move || unsafe {
        let mut effect = DROPEFFECT(0);
        source_target
            .DragEnter(&object, MODIFIERKEYS_FLAGS(0), at_source, &mut effect)
            .expect("enter source");
        source_target.DragLeave().expect("leave source");
        let mut effect = DROPEFFECT(0);
        sink_target
            .DragEnter(&object, MODIFIERKEYS_FLAGS(0), at_sink, &mut effect)
            .expect("enter sink");
        assert_eq!(effect, DROPEFFECT_COPY);
        sink_target
            .Drop(&object, MODIFIERKEYS_FLAGS(0), at_sink, &mut effect)
            .expect("drop sink");
    }));
    drive(
        log.clone(),
        vec![
            Box::new(move |_| {
                if let Some(body) = body.borrow_mut().take() {
                    body();
                }
                true
            }),
            Box::new(|log| {
                log.borrow()
                    .iter()
                    .any(|(_, e)| matches!(e, ShellEvent::FileDrag(FileDrag::Drop { .. })))
            }),
        ],
    );
    let timeline: Vec<(bool, &'static str)> = log
        .borrow()
        .iter()
        .filter_map(|(id, event)| match event {
            ShellEvent::FileDrag(FileDrag::Enter { .. }) => Some((*id == sink_id, "enter")),
            ShellEvent::FileDrag(FileDrag::Over { .. }) => Some((*id == sink_id, "over")),
            ShellEvent::FileDrag(FileDrag::Leave) => Some((*id == sink_id, "leave")),
            ShellEvent::FileDrag(FileDrag::Drop { .. }) => Some((*id == sink_id, "drop")),
            _ => None,
        })
        .collect();
    assert_eq!(
        timeline,
        vec![
            (false, "enter"),
            (false, "leave"),
            (true, "enter"),
            (true, "drop")
        ],
        "source={source_id:?} sink={sink_id:?}"
    );
    source.destroy();
    sink.destroy();
}

#[test]
fn clipboard_window_messages_reach_the_handler_as_control_shortcuts() {
    use aqua_core::{Key, Modifiers};
    let log: Log = Default::default();
    let window = Window::create(&hidden()).expect("window");
    let target = hwnd(window);
    let sent = Rc::new(RefCell::new(false));
    drive(
        log.clone(),
        vec![
            Box::new({
                let sent = sent.clone();
                move |_| {
                    for message in [0x0302u32, 0x0301, 0x0300] {
                        unsafe { SendMessageW(target, message, None, None) };
                    }
                    *sent.borrow_mut() = true;
                    true
                }
            }),
            Box::new(|log| {
                log.borrow()
                    .iter()
                    .filter(|(_, e)| matches!(e, ShellEvent::Input(InputEvent::KeyDown(_))))
                    .count()
                    >= 3
            }),
        ],
    );
    let letters: Vec<Key> = events_of(&log)
        .into_iter()
        .filter_map(|e| match e {
            ShellEvent::Input(InputEvent::KeyDown(k)) if k.modifiers == Modifiers::CONTROL => {
                Some(k.key)
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        letters,
        vec![Key::Char('v'), Key::Char('c'), Key::Char('x')]
    );
    window.destroy();
}

fn shown() -> WindowOptions {
    WindowOptions {
        visible: true,
        ..hidden()
    }
}

fn wait_for(event: ShellEvent) -> Step {
    Box::new(move |log| events_of(log).contains(&event))
}

fn once(body: impl FnOnce() + 'static) -> Step {
    let body = RefCell::new(Some(body));
    Box::new(move |_| {
        if let Some(body) = body.borrow_mut().take() {
            body();
        }
        true
    })
}

#[test]
fn restoring_a_minimized_window_shows_it_again_and_reports_the_change() {
    let log: Log = Default::default();
    let window = Window::create(&shown()).expect("window");
    drive(
        log.clone(),
        vec![
            once(move || window.minimize()),
            wait_for(ShellEvent::Minimized(true)),
            once(move || window.restore()),
            wait_for(ShellEvent::Minimized(false)),
        ],
    );
    assert!(!window.is_minimized());
    assert!(window.is_visible());
    window.destroy();
}

#[test]
fn restoring_a_window_that_is_not_minimized_keeps_it_maximized() {
    let log: Log = Default::default();
    let window = Window::create(&shown()).expect("window");
    drive(
        log.clone(),
        vec![
            once(move || window.toggle_maximize()),
            wait_for(ShellEvent::Maximized(true)),
            once(move || window.restore()),
        ],
    );
    assert!(window.is_maximized());
    window.destroy();
}

#[test]
fn activating_a_minimized_window_restores_it_and_brings_it_to_the_foreground() {
    let log: Log = Default::default();
    let window = Window::create(&shown()).expect("window");
    let other = Window::create(&shown()).expect("other window");
    let outcome = Rc::new(RefCell::new(None));
    let seen = outcome.clone();
    drive(
        log.clone(),
        vec![
            once(move || window.minimize()),
            wait_for(ShellEvent::Minimized(true)),
            once(move || {
                other.activate();
            }),
            once(move || *seen.borrow_mut() = Some(window.activate())),
            wait_for(ShellEvent::Minimized(false)),
        ],
    );
    assert_eq!(
        *outcome.borrow(),
        Some(aqua_shell_win32::Activation::Foreground)
    );
    assert!(window.is_foreground());
    assert!(!window.is_minimized());
    window.destroy();
    other.destroy();
}

fn has_caption(window: Window) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowLongW, GWL_STYLE, WS_CAPTION};
    let style = unsafe { GetWindowLongW(hwnd(window), GWL_STYLE) } as u32;
    style & WS_CAPTION.0 == WS_CAPTION.0
}

#[test]
fn fullscreen_covers_the_monitor_without_a_frame_and_leaving_restores_the_placement() {
    let log: Log = Default::default();
    let window = Window::create(&shown()).expect("window");
    window.set_position(120, 90);
    let windowed = window.outer_rect();
    let monitor = window.monitor().expect("monitor").bounds;
    let covered = Rc::new(RefCell::new(None));
    let seen = covered.clone();
    drive(
        log.clone(),
        vec![
            once(move || window.set_fullscreen(true).expect("enter fullscreen")),
            wait_for(ShellEvent::Fullscreen(true)),
            once(move || {
                *seen.borrow_mut() = Some((window.outer_rect(), has_caption(window)));
                window.set_fullscreen(false).expect("leave fullscreen");
            }),
            wait_for(ShellEvent::Fullscreen(false)),
        ],
    );
    assert_eq!(*covered.borrow(), Some((monitor, false)));
    assert_eq!(window.outer_rect(), windowed);
    assert!(has_caption(window));
    assert!(!window.is_fullscreen());
    window.destroy();
}

#[test]
fn a_maximized_window_returns_to_maximized_after_fullscreen() {
    let log: Log = Default::default();
    let window = Window::create(&shown()).expect("window");
    drive(
        log.clone(),
        vec![
            once(move || window.toggle_maximize()),
            wait_for(ShellEvent::Maximized(true)),
            once(move || window.set_fullscreen(true).expect("enter fullscreen")),
            wait_for(ShellEvent::Fullscreen(true)),
            once(move || assert!(!window.is_maximized())),
            once(move || window.set_fullscreen(false).expect("leave fullscreen")),
            wait_for(ShellEvent::Fullscreen(false)),
        ],
    );
    assert!(window.is_maximized());
    window.destroy();
}

#[test]
fn a_fullscreen_window_covers_its_monitor_again_after_display_and_dpi_changes() {
    let log: Log = Default::default();
    let window = Window::create(&shown()).expect("window");
    let monitor = window.monitor().expect("monitor").bounds;
    let dpi = (window.scale() * 96.0).round() as usize;
    let rects = Rc::new(RefCell::new(Vec::new()));
    let seen = rects.clone();
    drive(
        log.clone(),
        vec![
            once(move || window.set_fullscreen(true).expect("enter fullscreen")),
            wait_for(ShellEvent::Fullscreen(true)),
            once(move || {
                window.set_position(monitor.0 + 40, monitor.1 + 30);
                unsafe {
                    SendMessageW(
                        hwnd(window),
                        windows::Win32::UI::WindowsAndMessaging::WM_DISPLAYCHANGE,
                        Some(WPARAM(32)),
                        Some(LPARAM(0)),
                    )
                };
                seen.borrow_mut().push(window.outer_rect());
                let suggested = RECT {
                    left: monitor.0 + 10,
                    top: monitor.1 + 10,
                    right: monitor.0 + 400,
                    bottom: monitor.1 + 300,
                };
                unsafe {
                    SendMessageW(
                        hwnd(window),
                        WM_DPICHANGED,
                        Some(WPARAM(dpi | (dpi << 16))),
                        Some(LPARAM(&suggested as *const RECT as isize)),
                    )
                };
                seen.borrow_mut().push(window.outer_rect());
            }),
        ],
    );
    assert_eq!(*rects.borrow(), vec![monitor, monitor]);
    assert_eq!(
        window.monitor().map(|m| m.bounds),
        Some(monitor),
        "the monitor a fullscreen window reports is the one it covers"
    );
    window.destroy();
}

#[test]
fn creation_respects_the_client_bounds_before_any_resize_request() {
    use aqua_shell_win32::Chrome;
    for chrome in [Chrome::Native, Chrome::Custom] {
        for (requested, expected) in [
            ((740.0, 510.0), (420.0, 320.0)),
            ((240.0, 190.0), (300.0, 230.0)),
            ((360.0, 270.0), (360.0, 270.0)),
        ] {
            let window = Window::create(&WindowOptions {
                chrome,
                logical_size: requested,
                min_logical_size: Some((300.0, 230.0)),
                max_logical_size: Some((420.0, 320.0)),
                ..hidden()
            })
            .expect("window");
            let scale = window.scale();
            let actual = window.inner_size();
            window.destroy();
            assert_eq!(
                actual,
                (
                    (expected.0 * scale).round() as u32,
                    (expected.1 * scale).round() as u32
                ),
                "{chrome:?} requested {requested:?} at scale {scale}"
            );
        }
    }
}

#[test]
fn a_maximum_size_stops_the_window_growing_past_it() {
    let log: Log = Default::default();
    let window = Window::create(&shown()).expect("window");
    drive(
        log.clone(),
        vec![once(move || {
            window.set_max_logical_size(Some((300.0, 180.0)));
            window.set_logical_size(900.0, 700.0);
        })],
    );
    let (width, height) = window.inner_size();
    let scale = window.scale();
    assert!(
        f64::from(width) <= (300.0 * scale).round() && f64::from(height) <= (180.0 * scale).round(),
        "{width}x{height} at scale {scale}"
    );
    window.destroy();
}

#[test]
fn a_window_that_is_not_closable_greys_out_close_and_its_close_button_drags() {
    use aqua_protocol::{CaptionControl, CaptionRegion, DragRegions};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetMenuState, GetSystemMenu, MF_BYCOMMAND, MF_GRAYED, SC_CLOSE, WM_NCHITTEST,
    };
    let window = Window::create(&WindowOptions {
        chrome: aqua_shell_win32::Chrome::Custom,
        closable: false,
        ..shown()
    })
    .expect("window");
    window.set_drag_regions(&DragRegions {
        draggable: vec![],
        no_drag: vec![],
        caption_controls: vec![CaptionRegion {
            control: CaptionControl::Close,
            bounds: (200.0, 0.0, 40.0, 30.0),
        }],
    });
    let state = unsafe { GetMenuState(GetSystemMenu(hwnd(window), false), SC_CLOSE, MF_BYCOMMAND) };
    assert_ne!(state & MF_GRAYED.0, 0, "close is greyed in the system menu");
    let origin = client_origin(window);
    let scale = window.scale();
    let hit = |window: Window| {
        let x = origin.x + (220.0 * scale) as i32;
        let y = origin.y + (15.0 * scale) as i32;
        unsafe {
            SendMessageW(
                hwnd(window),
                WM_NCHITTEST,
                Some(WPARAM(0)),
                Some(LPARAM(((y as u16 as isize) << 16) | x as u16 as isize)),
            )
        }
        .0 as i32
    };
    assert_eq!(hit(window), aqua_shell_win32::regions::ht::CAPTION);
    window.set_closable(true);
    assert_eq!(hit(window), aqua_shell_win32::regions::ht::CLOSE);
    window.destroy();
}

#[test]
fn always_on_top_moves_the_window_into_and_out_of_the_topmost_band() {
    let window = Window::create(&shown()).expect("window");
    window.set_topmost(true).expect("topmost");
    assert!(window.is_topmost());
    window.set_topmost(false).expect("not topmost");
    assert!(!window.is_topmost());
    window.destroy();
}

#[test]
fn ending_the_session_allows_logoff_and_delivers_a_close_request_before_returning() {
    use std::sync::atomic::Ordering;
    use windows::Win32::UI::WindowsAndMessaging::{WM_ENDSESSION, WM_QUERYENDSESSION};
    const ENDSESSION_LOGOFF: isize = 0x8000_0000;
    let log: Log = Default::default();
    let window = Window::create(&hidden()).expect("window");
    let target = window.raw_hwnd();
    let sender = RefCell::new(None);
    let verdict = Rc::new(RefCell::new(None));
    let seen = verdict.clone();
    drive(
        log.clone(),
        vec![Box::new(move |_| {
            let finished = sender
                .borrow_mut()
                .get_or_insert_with(|| {
                    std::thread::spawn(move || {
                        let send = |message, wparam| unsafe {
                            SendMessageW(
                                HWND(target as *mut _),
                                message,
                                Some(WPARAM(wparam)),
                                Some(LPARAM(ENDSESSION_LOGOFF)),
                            )
                            .0
                        };
                        let allowed = send(WM_QUERYENDSESSION, 0);
                        let before = CLOSE_REQUESTS.load(Ordering::SeqCst);
                        send(WM_ENDSESSION, 1);
                        (allowed, CLOSE_REQUESTS.load(Ordering::SeqCst) - before)
                    })
                })
                .is_finished();
            match finished {
                true => {
                    let thread = sender.borrow_mut().take().expect("sender thread");
                    *seen.borrow_mut() = Some(thread.join().expect("sender"));
                    true
                }
                false => false,
            }
        })],
    );
    assert_eq!(*verdict.borrow(), Some((1, 1)));
    window.destroy();
}

#[test]
fn a_wheel_message_scrolls_by_the_lines_set_in_mouse_settings() {
    use aqua_core::ScrollDelta;
    use windows::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETWHEELSCROLLLINES, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
        WM_MOUSEWHEEL,
    };
    let mut lines = 0u32;
    unsafe {
        SystemParametersInfoW(
            SPI_GETWHEELSCROLLLINES,
            0,
            Some((&mut lines as *mut u32).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .expect("wheel lines");
    let log: Log = Default::default();
    let window = Window::create(&hidden()).expect("window");
    let target = hwnd(window);
    drive(
        log.clone(),
        vec![
            once(move || {
                let notch_down = (-120i16 as u16 as usize) << 16;
                unsafe { SendMessageW(target, WM_MOUSEWHEEL, Some(WPARAM(notch_down)), None) };
            }),
            Box::new(|log| {
                log.borrow()
                    .iter()
                    .any(|(_, e)| matches!(e, ShellEvent::Input(InputEvent::Scroll { .. })))
            }),
        ],
    );
    let deltas: Vec<ScrollDelta> = events_of(&log)
        .into_iter()
        .filter_map(|e| match e {
            ShellEvent::Input(InputEvent::Scroll { delta, .. }) => Some(delta),
            _ => None,
        })
        .collect();
    let travelled: f32 = deltas
        .iter()
        .map(|delta| match delta {
            ScrollDelta::Lines { y, .. } => y * ScrollDelta::NOTCH_PIXELS,
            ScrollDelta::Pixels { y, .. } => *y,
        })
        .sum();
    let expected = match lines {
        u32::MAX => window.inner_size().1 as f32 / window.scale() as f32,
        lines => lines as f32 / 3.0 * ScrollDelta::NOTCH_PIXELS,
    };
    assert_eq!(deltas.len(), 1);
    assert!(
        (travelled - expected).abs() < 0.01,
        "{travelled} for {lines} lines"
    );
    window.destroy();
}

struct KeyRelay {
    keys: std::sync::mpsc::Sender<aqua_core::Key>,
    finished: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Handler for KeyRelay {
    fn window_event(&mut self, _id: WindowId, event: ShellEvent) {
        if let ShellEvent::Input(InputEvent::KeyDown(key)) = event {
            self.keys
                .send(key.key)
                .expect("the typist outlives the loop");
        }
    }

    fn tick(&mut self, at: Instant) -> Option<Instant> {
        match self.finished.load(std::sync::atomic::Ordering::SeqCst) {
            true => {
                quit();
                None
            }
            false => Some(at + Duration::from_millis(5)),
        }
    }
}

fn keys_after_a_bare_menu_key(chrome: aqua_shell_win32::Chrome) -> Vec<aqua_core::Key> {
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows::Win32::UI::Input::KeyboardAndMouse::SetActiveWindow;
    use windows::Win32::UI::WindowsAndMessaging::{
        SC_KEYMENU, WM_CANCELMODE, WM_KEYDOWN, WM_KEYUP, WM_SYSCOMMAND,
    };
    let window = Window::create(&WindowOptions { chrome, ..hidden() }).expect("window");
    window.show_inactive();
    let _ = unsafe { SetActiveWindow(hwnd(window)) };
    let target = window.raw_hwnd();
    let (sender, received) = std::sync::mpsc::channel();
    let finished = std::sync::Arc::new(AtomicBool::new(false));
    let done = finished.clone();
    let typist = std::thread::spawn(move || {
        let post = |message, key: usize, flags: isize| {
            unsafe {
                PostMessageW(
                    Some(HWND(target as *mut _)),
                    message,
                    WPARAM(key),
                    LPARAM(flags),
                )
            }
            .expect("post key");
        };
        post(WM_SYSCOMMAND, SC_KEYMENU as usize, 0);
        post(WM_KEYDOWN, 0x41, 0x001E_0001);
        post(WM_KEYUP, 0x41, 0xC01E_0001u32 as i32 as isize);
        let first = received.recv_timeout(Duration::from_secs(3));
        post(WM_CANCELMODE, 0, 0);
        done.store(true, Ordering::SeqCst);
        first.into_iter().collect::<Vec<_>>()
    });
    run(KeyRelay {
        keys: sender,
        finished,
    })
    .expect("loop");
    window.destroy();
    typist.join().expect("typist")
}

#[test]
fn a_bare_alt_or_f10_does_not_open_menu_mode_and_swallow_the_next_key() {
    use aqua_shell_win32::Chrome;
    for chrome in [Chrome::Custom, Chrome::Native] {
        let keys = std::thread::spawn(move || keys_after_a_bare_menu_key(chrome))
            .join()
            .expect("window thread");
        assert_eq!(keys, vec![aqua_core::Key::Char('a')], "{chrome:?}");
    }
}

fn hit_at(window: Window, x: f64, y: f64) -> i32 {
    use windows::Win32::UI::WindowsAndMessaging::WM_NCHITTEST;
    let origin = client_origin(window);
    let scale = window.scale();
    let (x, y) = (origin.x + (x * scale) as i32, origin.y + (y * scale) as i32);
    unsafe {
        SendMessageW(
            hwnd(window),
            WM_NCHITTEST,
            Some(WPARAM(0)),
            Some(LPARAM(((y as u16 as isize) << 16) | x as u16 as isize)),
        )
    }
    .0 as i32
}

fn custom(options: WindowOptions) -> Window {
    Window::create(&WindowOptions {
        chrome: aqua_shell_win32::Chrome::Custom,
        titlebar_height: 36.0,
        ..options
    })
    .expect("window")
}

#[test]
fn the_custom_title_bar_and_client_share_a_single_pointer_visit() {
    use windows::Win32::UI::Controls::WM_MOUSELEAVE;
    use windows::Win32::UI::WindowsAndMessaging::{
        HTCAPTION, WM_MOUSEMOVE, WM_NCMOUSELEAVE, WM_NCMOUSEMOVE,
    };
    let log: Log = Default::default();
    let window = custom(hidden());
    drive(
        log.clone(),
        vec![
            once(move || {
                for message in [
                    WM_NCMOUSEMOVE,
                    WM_NCMOUSELEAVE,
                    WM_MOUSEMOVE,
                    WM_NCMOUSEMOVE,
                    WM_MOUSELEAVE,
                    WM_NCMOUSEMOVE,
                    WM_MOUSEMOVE,
                    WM_NCMOUSELEAVE,
                    WM_MOUSEMOVE,
                    WM_MOUSELEAVE,
                ] {
                    let hit = (message == WM_NCMOUSEMOVE).then_some(WPARAM(HTCAPTION as usize));
                    unsafe { SendMessageW(hwnd(window), message, hit, None) };
                }
            }),
            Box::new(|log| {
                events_of(log)
                    .iter()
                    .filter(|e| matches!(e, ShellEvent::Input(InputEvent::PointerMove(_))))
                    .count()
                    >= 6
            }),
        ],
    );
    let edges: Vec<_> = events_of(&log)
        .into_iter()
        .filter_map(|event| match event {
            ShellEvent::PointerEntered => Some("enter"),
            ShellEvent::PointerLeft => Some("leave"),
            ShellEvent::Input(InputEvent::PointerMove(_)) => Some("move"),
            _ => None,
        })
        .collect();
    window.destroy();
    assert_eq!(
        edges,
        ["enter", "move", "leave", "enter", "move", "move", "move", "move", "move", "leave"]
    );
}

#[test]
fn an_overlay_title_bar_drags_by_its_height_until_the_app_declares_its_own_regions() {
    use aqua_protocol::DragRegions;
    use aqua_shell_win32::regions::ht;
    let window = custom(hidden());
    assert_eq!(hit_at(window, 160.0, 30.0), ht::CAPTION);
    assert_eq!(hit_at(window, 160.0, 40.0), ht::CLIENT);
    window.set_drag_regions(&DragRegions {
        no_drag: vec![(150.0, 0.0, 40.0, 36.0)],
        ..Default::default()
    });
    assert_eq!(hit_at(window, 160.0, 30.0), ht::CLIENT, "hole in the band");
    assert_eq!(hit_at(window, 100.0, 30.0), ht::CAPTION);
    window.set_drag_regions(&DragRegions {
        draggable: vec![(0.0, 0.0, 50.0, 36.0)],
        ..Default::default()
    });
    assert_eq!(hit_at(window, 40.0, 30.0), ht::CAPTION);
    assert_eq!(hit_at(window, 160.0, 30.0), ht::CLIENT, "app is in charge");
    window.destroy();

    let bare = custom(WindowOptions {
        caption_buttons: false,
        ..hidden()
    });
    assert_eq!(hit_at(bare, 160.0, 30.0), ht::CLIENT);
    bare.destroy();
}

#[test]
fn the_apps_maximize_region_is_the_snap_layout_button_only_when_it_can_maximize() {
    use aqua_protocol::{CaptionControl, CaptionRegion, DragRegions};
    use aqua_shell_win32::regions::ht;
    let regions = DragRegions {
        caption_controls: vec![CaptionRegion {
            control: CaptionControl::Maximize,
            bounds: (200.0, 0.0, 46.0, 36.0),
        }],
        ..Default::default()
    };
    let hit = |maximizable| {
        let window = custom(WindowOptions {
            maximizable,
            ..hidden()
        });
        window.set_drag_regions(&regions);
        let code = hit_at(window, 220.0, 20.0);
        window.destroy();
        code
    };
    assert_eq!(hit(true), ht::MAXBUTTON);
    assert_eq!(hit(false), ht::CAPTION);
}
