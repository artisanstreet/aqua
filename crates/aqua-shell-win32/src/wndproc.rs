use crate::event::{Chrome, ShellEvent, WindowKind};
use crate::hooks::{self, RawMessage};
use crate::input::{self, PointerButtonSource, WheelAxis, WheelDevice, WheelMessage, WheelStep};
use crate::looping::turn;
use crate::pointer::{self, Device};
use crate::pointer_source;
use crate::regions::{self, ht, Geometry};
use crate::state::{self, PointerArea, Queued, WindowState};
use aqua_core::{
    CursorIcon, InputEvent, KeyEvent, Modifiers, Point, PointerDetail, PointerEvent, PointerKind,
};
use aqua_protocol::chrome::RectI;
use aqua_protocol::CaptionControl;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{ClientToScreen, PtInRect, ScreenToClient, ValidateRect};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, GetDpiForWindow, GetSystemMetricsForDpi,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, GetKeyboardLayout, GetKeyboardState, ReleaseCapture, SetCapture, ToUnicodeEx,
    TrackMouseEvent, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT,
};
use windows::Win32::UI::Input::{
    GetCurrentInputMessageSource, GetRawInputData, HRAWINPUT, IMDT_TOUCHPAD, INPUT_MESSAGE_SOURCE,
    RAWINPUT, RAWINPUTHEADER, RID_INPUT,
};
use windows::Win32::UI::WindowsAndMessaging::*;

pub(crate) static CLASS_NAME: [u16; 12] = {
    let text = *b"AquaShell32";
    let mut out = [0u16; 12];
    let mut i = 0;
    while i < 11 {
        out[i] = text[i] as u16;
        i += 1;
    }
    out
};

pub(crate) const WM_WAKE: u32 = WM_APP + 1;
pub(crate) const MODAL_TIMER: usize = 1;
const MA_NOACTIVATE_RESULT: isize = 3;

pub(crate) fn hwnd_from(raw: isize) -> HWND {
    HWND(raw as *mut _)
}

fn scale_of(raw: isize) -> f64 {
    state::window(raw, |w| w.scale).unwrap_or(1.0)
}

fn logical(raw: isize, point: (i32, i32)) -> Point {
    let scale = scale_of(raw);
    Point::new(
        (f64::from(point.0) / scale) as f32,
        (f64::from(point.1) / scale) as f32,
    )
}

fn emit_input(raw: isize, event: InputEvent) {
    state::emit(raw, ShellEvent::Input(event));
}

fn held(vk: i32) -> bool {
    let state = unsafe { GetKeyState(vk) };
    state < 0
}

fn current_modifiers() -> Modifiers {
    input::modifiers(held(0x10), held(0x11), held(0x12), held(0x5B) || held(0x5C))
}

fn sync_modifiers(raw: isize) -> Modifiers {
    let now = current_modifiers();
    let changed =
        state::window(raw, |w| std::mem::replace(&mut w.modifiers, now) != now).unwrap_or(false);
    if changed {
        emit_input(raw, InputEvent::ModifiersChanged(now));
    }
    now
}

fn pointer(raw: isize, point: (i32, i32)) -> PointerEvent {
    PointerEvent {
        contact: 0,
        kind: PointerKind::Mouse,
        position: logical(raw, point),
        buttons: state::window(raw, |w| w.buttons_down).unwrap_or(0),
        detail: PointerDetail::NOT_REPORTED,
    }
}

fn track(hwnd: HWND, raw: isize, area: PointerArea) {
    let Some(previous) = state::window(raw, |w| w.tracking.replace(area)) else {
        return;
    };
    if previous == Some(area) {
        return;
    }
    let mut request = TRACKMOUSEEVENT {
        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: match area {
            PointerArea::Frame => TME_LEAVE | TME_NONCLIENT,
            PointerArea::Client => TME_LEAVE,
        },
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    if let Err(error) = unsafe { TrackMouseEvent(&mut request) } {
        eprintln!("aqua: window {raw:#x} could not track the pointer leaving: {error}");
    }
    if area == PointerArea::Client {
        crate::touchpad::prepare(hwnd);
    }
    if previous.is_none() {
        state::emit(raw, ShellEvent::PointerEntered);
    }
}

fn leave(raw: isize, area: PointerArea) {
    let left = state::window(raw, |w| w.tracking.take_if(|current| *current == area));
    if left.flatten().is_some() {
        set_hover(raw, None);
        state::emit(raw, ShellEvent::PointerLeft);
    }
}

fn set_hover(raw: isize, hover: Option<CaptionControl>) {
    let changed =
        state::window(raw, |w| std::mem::replace(&mut w.hover, hover) != hover).unwrap_or(false);
    if changed {
        state::emit(raw, ShellEvent::CaptionHover(hover));
    }
}

fn pointer_button(
    hwnd: HWND,
    raw: isize,
    lparam: LPARAM,
    source: PointerButtonSource,
    pressed: bool,
) {
    sync_modifiers(raw);
    let (button, bit) = input::button(source);
    let (was, now) = state::window(raw, |w| {
        let was = w.buttons_down;
        if pressed {
            w.buttons_down |= bit
        } else {
            w.buttons_down &= !bit
        }
        (was, w.buttons_down)
    })
    .unwrap_or((0, 0));
    unsafe {
        if was == 0 && now != 0 {
            SetCapture(hwnd);
        } else if was != 0 && now == 0 {
            let _ = ReleaseCapture();
        }
    }
    let event = pointer(raw, input::point_from_lparam(lparam.0));
    emit_input(
        raw,
        if pressed {
            InputEvent::PointerDown(event, button)
        } else {
            InputEvent::PointerUp(event, button)
        },
    );
}

fn character_for(vk: u16, lparam: LPARAM, modifiers: Modifiers) -> Option<char> {
    let mut keys = [0u8; 256];
    unsafe { GetKeyboardState(&mut keys) }.ok()?;
    if !modifiers.contains(Modifiers::ALT) {
        keys[0x11] = 0;
        keys[0xA2] = 0;
        keys[0xA3] = 0;
    }
    let scan = ((lparam.0 >> 16) & 0xFF) as u32;
    let mut out = [0u16; 8];
    let count = unsafe {
        ToUnicodeEx(
            u32::from(vk),
            scan,
            &keys,
            &mut out,
            0x4,
            Some(GetKeyboardLayout(0)),
        )
    };
    (count > 0)
        .then(|| char::decode_utf16(out[..count as usize].iter().copied()).next())
        .flatten()
        .and_then(Result::ok)
}

fn key(raw: isize, wparam: WPARAM, lparam: LPARAM, pressed: bool) {
    let vk = wparam.0 as u16;
    let modifiers = sync_modifiers(raw);
    if input::is_modifier_key(vk) {
        return;
    }
    if pressed && let Some(named) = input::named_key(vk) {
        let end = match named {
            aqua_core::NamedKey::Escape | aqua_core::NamedKey::Backspace => input::EndKey::Cancel,
            _ => input::EndKey::Commit,
        };
        if let Some(event) = input::finish_key(raw, end) {
            emit_input(raw, InputEvent::Ime(event));
            if end == input::EndKey::Cancel {
                return;
            }
        }
    }
    let character = match input::named_key(vk) {
        Some(_) => None,
        None => character_for(vk, lparam, modifiers),
    };
    let event = KeyEvent {
        key: input::resolve_key(vk, character),
        modifiers,
        repeat: pressed && input::is_repeat(lparam.0),
    };
    emit_input(
        raw,
        if pressed {
            InputEvent::KeyDown(event)
        } else {
            InputEvent::KeyUp(event)
        },
    );
}

fn pointer_contact(hwnd: HWND, raw: isize, wparam: WPARAM) -> Option<LRESULT> {
    let id = (wparam.0 & 0xFFFF) as u32;
    let Some(device) = pointer_source::kind_of(id) else {
        return crate::touchpad::process(raw, id).then_some(LRESULT(0));
    };
    let reading = pointer_source::read(id, device)?;
    let mut at = POINT {
        x: reading.screen.0,
        y: reading.screen.1,
    };
    let _ = unsafe { ScreenToClient(hwnd, &mut at) };
    sync_modifiers(raw);
    let sample = pointer::Sample {
        id,
        device,
        flags: reading.flags,
        pen_flags: reading.pen_flags,
        position: logical(raw, (at.x, at.y)),
        detail: pointer::logical_detail(reading.detail, scale_of(raw)),
    };
    let previous = state::window(raw, |w| w.touch_buttons.get(&id).copied().unwrap_or(0))?;
    let (events, held) = pointer::translate(previous, &sample);
    state::window(raw, |w| match held {
        0 if sample.device == Device::Touch => {
            w.touch_buttons.remove(&id);
        }
        held => {
            w.touch_buttons.insert(id, held);
        }
    });
    events.into_iter().for_each(|event| emit_input(raw, event));
    Some(LRESULT(0))
}

fn pointer_gone(raw: isize, wparam: WPARAM, cancel: bool) -> Option<LRESULT> {
    let id = (wparam.0 & 0xFFFF) as u32;
    let held = state::window(raw, |w| w.touch_buttons.remove(&id))??;
    match (cancel, held) {
        (true, held) if held != 0 => emit_input(
            raw,
            InputEvent::PointerCancel {
                contact: pointer::contact_id(id),
            },
        ),
        _ => state::emit(raw, ShellEvent::PointerLeft),
    }
    Some(LRESULT(0))
}

fn fullscreen(raw: isize) -> bool {
    state::window(raw, |w| w.presentation.is_fullscreen()).unwrap_or(false)
}

fn frame_border(hwnd: HWND) -> i32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    unsafe {
        GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
    }
}

fn on_title_band(window: &WindowState, client: (i32, i32)) -> bool {
    let undeclared =
        window.regions.draggable.is_empty() && window.regions.caption_controls.is_empty();
    let within = |band: f64| (0..(band * window.scale).round() as i32).contains(&client.1);
    let hole = || {
        window
            .rects
            .no_drag
            .iter()
            .any(|rect| rect.contains(client.0, client.1))
    };
    undeclared && window.title_band.is_some_and(within) && !hole()
}

fn hit_test(hwnd: HWND, raw: isize, lparam: LPARAM) -> Option<i32> {
    let custom = state::window(raw, |w| w.chrome == Chrome::Custom)?;
    custom.then_some(())?;
    let mut window = RECT::default();
    let _ = unsafe { GetWindowRect(hwnd, &mut window) };
    let mut origin = POINT::default();
    let _ = unsafe { ClientToScreen(hwnd, &mut origin) };
    let point = input::point_from_lparam(lparam.0);
    let border = frame_border(hwnd).max(0) as u32;
    let maximized = unsafe { IsZoomed(hwnd).as_bool() };
    state::window(raw, |w| {
        let geometry = Geometry {
            point,
            window: RectI {
                left: window.left,
                top: window.top,
                right: window.right,
                bottom: window.bottom,
            },
            client_origin: (origin.x, origin.y),
            border,
            maximized,
            resizable: w.resizable,
            minimizable: w.minimizable,
        };
        let client = (point.0 - origin.x, point.1 - origin.y);
        match regions::hit_test(&geometry, &w.rects) {
            ht::CLOSE if !w.closable => ht::CAPTION,
            ht::MAXBUTTON if !w.maximizable => ht::CAPTION,
            ht::CLIENT if on_title_band(w, client) => ht::CAPTION,
            code => code,
        }
    })
}

fn caption_for(hit: i32) -> Option<CaptionControl> {
    match hit {
        ht::MINBUTTON => Some(CaptionControl::Minimize),
        ht::MAXBUTTON => Some(CaptionControl::Maximize),
        ht::CLOSE => Some(CaptionControl::Close),
        _ => None,
    }
}

fn cursor_for(icon: CursorIcon) -> Option<PCWSTR> {
    match icon {
        CursorIcon::Default => Some(IDC_ARROW),
        CursorIcon::Text => Some(IDC_IBEAM),
        CursorIcon::Pointer | CursorIcon::Grab => Some(IDC_HAND),
        CursorIcon::Crosshair => Some(IDC_CROSS),
        CursorIcon::Move | CursorIcon::Grabbing => Some(IDC_SIZEALL),
        CursorIcon::NotAllowed => Some(IDC_NO),
        CursorIcon::EwResize | CursorIcon::ColResize => Some(IDC_SIZEWE),
        CursorIcon::NsResize | CursorIcon::RowResize => Some(IDC_SIZENS),
        CursorIcon::NeswResize => Some(IDC_SIZENESW),
        CursorIcon::NwseResize => Some(IDC_SIZENWSE),
        CursorIcon::Wait => Some(IDC_WAIT),
        CursorIcon::Progress => Some(IDC_APPSTARTING),
        CursorIcon::Help => Some(IDC_HELP),
        CursorIcon::Hidden => None,
    }
}

fn apply_cursor(icon: CursorIcon) {
    unsafe {
        match cursor_for(icon) {
            Some(name) => {
                if let Ok(cursor) = LoadCursorW(None, name) {
                    SetCursor(Some(cursor));
                }
            }
            None => {
                SetCursor(None);
            }
        }
    }
}

pub(crate) fn refresh_cursor(hwnd: HWND) {
    let raw = hwnd.0 as isize;
    let mut screen = POINT::default();
    let mut client = RECT::default();
    let inside = unsafe {
        GetCursorPos(&mut screen).is_ok() && WindowFromPoint(screen) == hwnd && {
            let mut point = screen;
            ScreenToClient(hwnd, &mut point).as_bool()
                && GetClientRect(hwnd, &mut client).is_ok()
                && PtInRect(&client, point).as_bool()
        }
    };
    if inside {
        let coordinates = ((screen.y as u16 as u32) << 16) | screen.x as u16 as u32;
        let hit = unsafe {
            SendMessageW(
                hwnd,
                WM_NCHITTEST,
                Some(WPARAM(0)),
                Some(LPARAM(coordinates as isize)),
            )
        };
        if hit.0 == ht::CLIENT as isize
            && let Some(icon) = state::window(raw, |w| w.cursor)
        {
            apply_cursor(icon);
        }
    }
}

fn wheel_device() -> WheelDevice {
    let mut source = INPUT_MESSAGE_SOURCE::default();
    match unsafe { GetCurrentInputMessageSource(&mut source) } {
        Ok(()) if source.deviceType == IMDT_TOUCHPAD => WheelDevice::Touchpad,
        Ok(()) => WheelDevice::Wheel,
        Err(error) => {
            eprintln!("aqua: the device behind a wheel message is unknown: {error}");
            WheelDevice::Wheel
        }
    }
}

fn wheel_step(axis: WheelAxis) -> WheelStep {
    let action = match axis {
        WheelAxis::Vertical => SPI_GETWHEELSCROLLLINES,
        WheelAxis::Horizontal => SPI_GETWHEELSCROLLCHARS,
    };
    let mut setting = 0u32;
    let read = unsafe {
        SystemParametersInfoW(
            action,
            0,
            Some((&mut setting as *mut u32).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    match read {
        Ok(()) => WheelStep::from_setting(setting),
        Err(error) => {
            eprintln!("aqua: reading the {axis:?} wheel setting failed: {error}");
            WheelStep::Lines(input::DEFAULT_WHEEL_STEP)
        }
    }
}

fn page_length(hwnd: HWND, raw: isize, axis: WheelAxis) -> f32 {
    let mut client = RECT::default();
    let _ = unsafe { GetClientRect(hwnd, &mut client) };
    let corner = logical(raw, (client.right, client.bottom));
    match axis {
        WheelAxis::Vertical => corner.y,
        WheelAxis::Horizontal => corner.x,
    }
}

fn client_point(hwnd: HWND, lparam: LPARAM) -> (i32, i32) {
    let (x, y) = input::point_from_lparam(lparam.0);
    let mut point = POINT { x, y };
    let _ = unsafe { ScreenToClient(hwnd, &mut point) };
    (point.x, point.y)
}

fn raw_mouse(raw: isize, lparam: LPARAM) {
    let mut size = 0u32;
    let header = std::mem::size_of::<RAWINPUTHEADER>() as u32;
    let handle = HRAWINPUT(lparam.0 as *mut _);
    unsafe {
        GetRawInputData(handle, RID_INPUT, None, &mut size, header);
        let mut buffer = vec![0u8; size as usize];
        let read = GetRawInputData(
            handle,
            RID_INPUT,
            Some(buffer.as_mut_ptr().cast()),
            &mut size,
            header,
        );
        if read == size && size as usize >= std::mem::size_of::<RAWINPUT>().min(size as usize) {
            let input = &*(buffer.as_ptr() as *const RAWINPUT);
            if input.header.dwType == 0 {
                let mouse = input.data.mouse;
                state::emit(
                    raw,
                    ShellEvent::RawMouse {
                        dx: mouse.lLastX,
                        dy: mouse.lLastY,
                    },
                );
            }
        }
    }
}

fn report_client_size(hwnd: HWND, raw: isize) {
    let mut client = RECT::default();
    let known = unsafe { GetClientRect(hwnd, &mut client) }.is_ok();
    if known && client.right > 0 && client.bottom > 0 {
        state::emit(
            raw,
            ShellEvent::Resized {
                width: client.right as u32,
                height: client.bottom as u32,
            },
        );
    }
}

fn track_size(
    hwnd: HWND,
    kind: WindowKind,
    chrome: Chrome,
    scale: f64,
    (width, height): (f64, f64),
) -> POINT {
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: (width * scale).round() as i32,
        bottom: (height * scale).round() as i32,
    };
    if kind == WindowKind::Normal && chrome == Chrome::Native {
        unsafe {
            let style = WINDOW_STYLE(GetWindowLongW(hwnd, GWL_STYLE) as u32);
            let ex = WINDOW_EX_STYLE(GetWindowLongW(hwnd, GWL_EXSTYLE) as u32);
            let _ = AdjustWindowRectExForDpi(&mut rect, style, false, ex, GetDpiForWindow(hwnd));
        }
    }
    POINT {
        x: rect.right - rect.left,
        y: rect.bottom - rect.top,
    }
}

fn constrain_tracking(hwnd: HWND, raw: isize, info: &mut MINMAXINFO) -> Option<LRESULT> {
    let (min, max, scale, chrome, kind, fullscreen) = state::window(raw, |w| {
        (
            w.min_logical,
            w.max_logical,
            w.scale,
            w.chrome,
            w.kind,
            w.presentation.is_fullscreen(),
        )
    })?;
    match (fullscreen, min, max) {
        (true, ..) | (false, None, None) => None,
        (false, min, max) => {
            if let Some(min) = min {
                info.ptMinTrackSize = track_size(hwnd, kind, chrome, scale, min);
            }
            if let Some(max) = max {
                info.ptMaxTrackSize = track_size(hwnd, kind, chrome, scale, max);
            }
            Some(LRESULT(0))
        }
    }
}

pub(crate) unsafe extern "system" fn wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg == WM_NULL && crate::null_trace::enabled() {
        true => {
            let entry = crate::null_trace::qpc();
            let result = unsafe { dispatch(hwnd, msg, wparam, lparam) };
            crate::null_trace::record(entry, crate::null_trace::qpc());
            result
        }
        false => unsafe { dispatch(hwnd, msg, wparam, lparam) },
    }
}

unsafe fn dispatch(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let raw = hwnd.0 as isize;
    crate::wake_trace::record_sent(msg);
    if !state::with(|s| s.windows.contains_key(&raw)) {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let hooked = hooks::window_message(&RawMessage {
        hwnd: match msg {
            WM_GETOBJECT => crate::popup::accessibility_provider(raw),
            _ => raw,
        },
        message: msg,
        wparam: wparam.0,
        lparam: lparam.0,
    });
    if let Some(result) = hooked {
        return LRESULT(result);
    }
    let handled = match msg {
        WM_POINTERDOWN | WM_POINTERUPDATE | WM_POINTERUP => pointer_contact(hwnd, raw, wparam),
        WM_POINTERCAPTURECHANGED => pointer_gone(raw, wparam, true),
        WM_POINTERLEAVE => pointer_gone(raw, wparam, false),
        crate::touchpad::WM_STOPINERTIA | crate::touchpad::WM_ENDINERTIA => {
            crate::touchpad::stop(raw).then_some(LRESULT(0))
        }
        DM_POINTERHITTEST => {
            crate::touchpad::follow(raw, (wparam.0 & 0xFFFF) as u32).then_some(LRESULT(0))
        }
        WM_ERASEBKGND => Some(LRESULT(1)),
        WM_PAINT => {
            unsafe {
                let _ = ValidateRect(Some(hwnd), None);
            }
            state::window(raw, |w| {
                if !std::mem::take(&mut w.resized_since_paint) {
                    w.redraw_pending = true;
                }
            });
            Some(LRESULT(0))
        }
        WM_WAKE => {
            crate::looping::wake_delivered();
            state::with(|s| s.queue.push_back(Queued::Wake));
            Some(LRESULT(0))
        }
        WM_MOUSEACTIVATE => state::window(raw, |w| w.kind != WindowKind::Normal)
            .unwrap_or(false)
            .then_some(LRESULT(MA_NOACTIVATE_RESULT)),
        WM_GETMINMAXINFO => {
            constrain_tracking(hwnd, raw, unsafe { &mut *(lparam.0 as *mut MINMAXINFO) })
        }
        WM_NCCALCSIZE if wparam.0 != 0 && fullscreen(raw) => Some(LRESULT(0)),
        WM_NCCALCSIZE if wparam.0 != 0 => {
            let custom = state::window(raw, |w| {
                w.chrome == Chrome::Custom && w.kind == WindowKind::Normal
            })
            .unwrap_or(false);
            custom.then(|| {
                if unsafe { IsZoomed(hwnd).as_bool() } {
                    let params = unsafe { &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS) };
                    let border = frame_border(hwnd);
                    params.rgrc[0].left += border;
                    params.rgrc[0].right -= border;
                    params.rgrc[0].top += border;
                    params.rgrc[0].bottom -= border;
                }
                LRESULT(0)
            })
        }
        WM_NCHITTEST if fullscreen(raw) => Some(LRESULT(ht::CLIENT as isize)),
        WM_NCHITTEST => hit_test(hwnd, raw, lparam).map(|code| LRESULT(code as isize)),
        WM_NCMOUSEMOVE => {
            let custom = state::window(raw, |w| w.chrome == Chrome::Custom).unwrap_or(false);
            if custom {
                track(hwnd, raw, PointerArea::Frame);
                set_hover(raw, caption_for(wparam.0 as i32));
                let point = client_point(hwnd, lparam);
                emit_input(raw, InputEvent::PointerMove(pointer(raw, point)));
            }
            None
        }
        WM_NCMOUSELEAVE => {
            leave(raw, PointerArea::Frame);
            None
        }
        WM_NCLBUTTONDOWN if caption_for(wparam.0 as i32).is_some() => Some(LRESULT(0)),
        WM_NCLBUTTONUP if caption_for(wparam.0 as i32).is_some() => {
            let command = match wparam.0 as i32 {
                ht::MINBUTTON => SC_MINIMIZE,
                ht::MAXBUTTON if unsafe { IsZoomed(hwnd).as_bool() } => SC_RESTORE,
                ht::MAXBUTTON => SC_MAXIMIZE,
                _ => SC_CLOSE,
            };
            let _ = unsafe {
                PostMessageW(
                    Some(hwnd),
                    WM_SYSCOMMAND,
                    WPARAM(command as usize),
                    LPARAM(0),
                )
            };
            Some(LRESULT(0))
        }
        WM_SETCURSOR if (lparam.0 & 0xFFFF) as i32 == ht::CLIENT => {
            let icon = state::window(raw, |w| w.cursor).unwrap_or(CursorIcon::Default);
            apply_cursor(icon);
            Some(LRESULT(1))
        }
        WM_SIZE => {
            let width = (lparam.0 & 0xFFFF) as u32;
            let height = ((lparam.0 >> 16) & 0xFFFF) as u32;
            let minimized = wparam.0 as u32 == SIZE_MINIMIZED;
            let was = state::window(raw, |w| std::mem::replace(&mut w.minimized, minimized))
                .unwrap_or(false);
            if minimized != was {
                state::emit(raw, ShellEvent::Minimized(minimized));
            }
            if !minimized {
                state::emit(
                    raw,
                    ShellEvent::Maximized(wparam.0 as u32 == SIZE_MAXIMIZED),
                );
                state::window(raw, |w| w.resized_since_paint = true);
                state::emit(raw, ShellEvent::Resized { width, height });
                if state::with(|s| s.in_modal) {
                    turn();
                }
            }
            Some(LRESULT(0))
        }
        WM_MOVE => {
            let mut rect = RECT::default();
            let _ = unsafe { GetWindowRect(hwnd, &mut rect) };
            state::emit(
                raw,
                ShellEvent::Moved {
                    x: rect.left,
                    y: rect.top,
                },
            );
            None
        }
        WM_DPICHANGED if state::window(raw, |w| w.kind == WindowKind::Popup).unwrap_or(false) => {
            Some(LRESULT(0))
        }
        WM_DPICHANGED => {
            let dpi = (wparam.0 & 0xFFFF) as u32;
            let scale = f64::from(dpi) / 96.0;
            state::window(raw, |w| {
                w.scale = scale;
                w.rects = regions::drag_rects(&w.regions, scale);
            });
            state::emit(raw, ShellEvent::ScaleChanged { scale });
            let suggested = unsafe { &*(lparam.0 as *const RECT) };
            let placed = match fullscreen(raw) {
                true => crate::fullscreen::refit_to(hwnd, suggested),
                false => unsafe {
                    SetWindowPos(
                        hwnd,
                        None,
                        suggested.left,
                        suggested.top,
                        suggested.right - suggested.left,
                        suggested.bottom - suggested.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    )
                }
                .map_err(|e| crate::event::win32("SetWindowPos", e)),
            };
            if let Err(error) = placed {
                eprintln!("aqua: window {raw:#x} could not follow its DPI change: {error}");
            }
            report_client_size(hwnd, raw);
            Some(LRESULT(0))
        }
        WM_DISPLAYCHANGE => {
            crate::window::forget_refresh_rates();
            if let Err(error) = crate::fullscreen::refit(hwnd) {
                eprintln!("aqua: fullscreen window {raw:#x} could not cover its monitor after a display change: {error}");
            }
            state::emit(raw, ShellEvent::DisplayChanged);
            None
        }
        WM_SETTINGCHANGE | WM_THEMECHANGED | WM_DWMCOMPOSITIONCHANGED | WM_SYSCOLORCHANGE => {
            state::emit(raw, ShellEvent::PreferencesChanged);
            None
        }
        WM_ENTERSIZEMOVE => {
            state::with(|s| s.in_modal = true);
            unsafe { SetTimer(Some(hwnd), MODAL_TIMER, 10, None) };
            None
        }
        WM_EXITSIZEMOVE => {
            state::with(|s| s.in_modal = false);
            let _ = unsafe { KillTimer(Some(hwnd), MODAL_TIMER) };
            None
        }
        WM_TIMER if wparam.0 == MODAL_TIMER => {
            turn();
            Some(LRESULT(0))
        }
        WM_SETFOCUS => {
            state::emit(raw, ShellEvent::Focused(true));
            crate::keyboard_capture::focus_changed(raw, true);
            sync_modifiers(raw);
            None
        }
        WM_KILLFOCUS => {
            if let Some(event) = input::finish_key(raw, input::EndKey::Commit) {
                emit_input(raw, InputEvent::Ime(event));
            }
            state::emit(raw, ShellEvent::Focused(false));
            crate::keyboard_capture::focus_changed(raw, false);
            let changed = state::window(raw, |w| {
                std::mem::replace(&mut w.modifiers, Modifiers::NONE) != Modifiers::NONE
            })
            .unwrap_or(false);
            if changed {
                emit_input(raw, InputEvent::ModifiersChanged(Modifiers::NONE));
            }
            None
        }
        WM_CAPTURECHANGED => {
            let lost = state::window(raw, |w| w.buttons_down != 0 && lparam.0 != hwnd.0 as isize)
                .unwrap_or(false);
            if lost {
                state::window(raw, |w| w.buttons_down = 0);
                emit_input(raw, InputEvent::PointerCancel { contact: 0 });
            }
            None
        }
        WM_CLOSE => {
            state::emit(raw, ShellEvent::CloseRequested);
            Some(LRESULT(0))
        }
        WM_QUERYENDSESSION => Some(LRESULT(1)),
        WM_ENDSESSION if wparam.0 != 0 => {
            state::emit(raw, ShellEvent::CloseRequested);
            turn();
            Some(LRESULT(0))
        }
        WM_ENDSESSION => Some(LRESULT(0)),
        WM_DESTROY => {
            crate::drop_target::revoke(hwnd);
            crate::touchpad::close(raw);
            crate::looping::wake_delivered();
            state::emit(raw, ShellEvent::Destroyed);
            let empty = state::with(|s| {
                s.windows.remove(&raw);
                s.windows.is_empty()
            });
            if empty {
                unsafe { PostQuitMessage(0) };
            }
            Some(LRESULT(0))
        }
        WM_MOUSEMOVE => {
            track(hwnd, raw, PointerArea::Client);
            set_hover(raw, None);
            sync_modifiers(raw);
            let event = pointer(raw, input::point_from_lparam(lparam.0));
            emit_input(raw, InputEvent::PointerMove(event));
            Some(LRESULT(0))
        }
        WM_MOUSELEAVE => {
            leave(raw, PointerArea::Client);
            Some(LRESULT(0))
        }
        WM_LBUTTONDOWN | WM_LBUTTONUP => {
            pointer_button(
                hwnd,
                raw,
                lparam,
                PointerButtonSource::Left,
                msg == WM_LBUTTONDOWN,
            );
            Some(LRESULT(0))
        }
        WM_RBUTTONDOWN | WM_RBUTTONUP => {
            pointer_button(
                hwnd,
                raw,
                lparam,
                PointerButtonSource::Right,
                msg == WM_RBUTTONDOWN,
            );
            Some(LRESULT(0))
        }
        WM_MBUTTONDOWN | WM_MBUTTONUP => {
            pointer_button(
                hwnd,
                raw,
                lparam,
                PointerButtonSource::Middle,
                msg == WM_MBUTTONDOWN,
            );
            Some(LRESULT(0))
        }
        WM_XBUTTONDOWN | WM_XBUTTONUP => {
            let which = PointerButtonSource::X(((wparam.0 >> 16) & 0xFFFF) as u16);
            pointer_button(hwnd, raw, lparam, which, msg == WM_XBUTTONDOWN);
            Some(LRESULT(1))
        }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            sync_modifiers(raw);
            let axis = match msg {
                WM_MOUSEWHEEL => WheelAxis::Vertical,
                _ => WheelAxis::Horizontal,
            };
            let device = wheel_device();
            let delta = input::wheel_scroll(&WheelMessage {
                axis,
                device,
                raw_delta: input::wheel_delta(wparam.0),
                step: wheel_step(axis),
                page: page_length(hwnd, raw, axis),
            });
            if !delta.is_zero() {
                let at = logical(raw, client_point(hwnd, lparam));
                emit_input(
                    raw,
                    InputEvent::Scroll {
                        at,
                        delta,
                        phase: aqua_core::ScrollPhase::NotReported,
                        source: match device {
                            WheelDevice::Touchpad => aqua_core::ScrollSource::Fingers,
                            WheelDevice::Wheel => aqua_core::ScrollSource::Wheel,
                        },
                    },
                );
            }
            Some(LRESULT(0))
        }
        WM_KEYDOWN | WM_KEYUP => {
            crate::keyboard_capture::key(raw, lparam.0, msg == WM_KEYDOWN);
            key(raw, wparam, lparam, msg == WM_KEYDOWN);
            Some(LRESULT(0))
        }
        input::WM_CUT | input::WM_COPY | input::WM_PASTE => {
            if let Some(event) = input::clipboard_shortcut(msg) {
                emit_input(raw, InputEvent::KeyDown(event));
            }
            Some(LRESULT(0))
        }
        WM_SYSKEYDOWN | WM_SYSKEYUP => {
            crate::keyboard_capture::key(raw, lparam.0, msg == WM_SYSKEYDOWN);
            key(raw, wparam, lparam, msg == WM_SYSKEYDOWN);
            crate::keyboard_capture::captured(raw).then_some(LRESULT(0))
        }
        WM_SYSCOMMAND if input::is_bare_menu_key(wparam.0, lparam.0) => Some(LRESULT(0)),
        WM_DEADCHAR | WM_SYSDEADCHAR => {
            let events = state::window(raw, |w| {
                if input::is_shortcut(w.modifiers) {
                    Vec::new()
                } else {
                    w.text.dead_key(wparam.0 as u16)
                }
            });
            for event in events.into_iter().flatten() {
                emit_input(raw, event);
            }
            Some(LRESULT(0))
        }
        WM_SYSCHAR if !state::window(raw, |w| w.text.has_dead_key()).unwrap_or(false) => {
            (wparam.0 != 0x20 || crate::keyboard_capture::captured(raw)).then_some(LRESULT(0))
        }
        WM_CHAR | WM_SYSCHAR => {
            let event = state::window(raw, |w| {
                if input::is_shortcut(w.modifiers) {
                    None
                } else {
                    w.text.character(wparam.0 as u16)
                }
            });
            if let Some(event) = event.flatten() {
                emit_input(raw, event);
            }
            Some(LRESULT(0))
        }
        WM_INPUT => {
            if state::window(raw, |w| w.raw_mouse).unwrap_or(false) {
                raw_mouse(raw, lparam);
            }
            None
        }
        _ => None,
    };
    handled.unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) })
}
