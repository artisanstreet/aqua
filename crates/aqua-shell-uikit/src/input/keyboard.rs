use std::cell::{Cell, RefCell};

use aqua_core::{
    HardwareKey, HidUsage, InputEvent, Key, KeyChange, KeyEvent, KeyboardCapture, Modifiers,
    NamedKey,
};
use aqua_protocol::WindowId;
use aqua_shell::ShellEvent;
use aqua_shell_apple::looping::{callback_done, emit};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2_foundation::{NSDate, NSRunLoop, NSRunLoopCommonModes, NSSet, NSTimer};
use objc2_ui_kit::{UIKey, UIKeyModifierFlags, UIPress};

use crate::model::held::HeldModifiers;
use crate::model::keys::{self, Route};
use crate::model::repeat::{KeyRepeat, RepeatChange, RepeatTiming};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Typing {
    App,
    TextSystem,
}

#[derive(Debug, Clone, PartialEq)]
struct Repeated {
    window: WindowId,
    usage: u16,
    event: KeyEvent,
    text: Option<String>,
}

thread_local! {
    static CAPTURED: Cell<Option<WindowId>> = const { Cell::new(None) };
    static HELD: Cell<HeldModifiers> = const { Cell::new(HeldModifiers::NONE) };
    static REPEAT: RefCell<KeyRepeat<Repeated>> = const { RefCell::new(KeyRepeat::Idle) };
    static TIMER: RefCell<Option<Retained<NSTimer>>> = const { RefCell::new(None) };
}

fn modifiers(flags: UIKeyModifierFlags) -> Modifiers {
    [
        (UIKeyModifierFlags::Shift, Modifiers::SHIFT),
        (UIKeyModifierFlags::Control, Modifiers::CONTROL),
        (UIKeyModifierFlags::Alternate, Modifiers::ALT),
        (UIKeyModifierFlags::Command, Modifiers::LOGO),
    ]
    .into_iter()
    .filter(|(flag, _)| flags.contains(*flag))
    .fold(Modifiers::NONE, |held, (_, modifier)| held.union(modifier))
}

fn key_event(key: &UIKey) -> Option<KeyEvent> {
    let usage = u32::try_from(key.keyCode().0).ok()?;
    let typed = key.charactersIgnoringModifiers().to_string();
    Some(KeyEvent {
        key: keys::key(usage, &typed)?,
        modifiers: modifiers(key.modifierFlags()),
        repeat: false,
    })
}

fn input(id: WindowId, event: InputEvent) {
    emit(id, ShellEvent::Input(event));
}

pub(crate) fn capture(id: WindowId, capture: KeyboardCapture) {
    match capture {
        KeyboardCapture::Held => CAPTURED.set(Some(id)),
        KeyboardCapture::Released if CAPTURED.get() == Some(id) => CAPTURED.set(None),
        KeyboardCapture::Released => {}
    }
}

fn usage_of(key: &UIKey) -> u16 {
    u16::try_from(key.keyCode().0).expect("invariant: a HID keyboard usage fits in 16 bits")
}

fn hardware(id: WindowId, usage: u16, change: KeyChange) {
    if CAPTURED.get() == Some(id) && usage >= 4 {
        emit(
            id,
            ShellEvent::HardwareKey(HardwareKey {
                usage: HidUsage::new(usage),
                change,
            }),
        );
    }
}

fn hold(id: WindowId, change: impl FnOnce(HeldModifiers) -> HeldModifiers) {
    let before = HELD.get();
    let after = change(before);
    HELD.set(after);
    if before.modifiers() != after.modifiers() {
        input(id, InputEvent::ModifiersChanged(after.modifiers()));
    }
}

fn fire() {
    let due = REPEAT.with_borrow(|repeat| repeat.action().cloned());
    let Some(Repeated {
        window,
        usage,
        event,
        text,
    }) = due
    else {
        return;
    };
    hardware(window, usage, KeyChange::Repeat);
    input(
        window,
        InputEvent::KeyDown(KeyEvent {
            repeat: true,
            ..event
        }),
    );
    if let Some(text) = text {
        input(window, InputEvent::TextInput { text });
    }
    callback_done();
}

fn stop_timer() {
    if let Some(timer) = TIMER.take() {
        timer.invalidate();
    }
}

fn start_timer(timing: RepeatTiming) {
    stop_timer();
    let block = RcBlock::new(|_: std::ptr::NonNull<NSTimer>| fire());
    let timer = unsafe {
        NSTimer::timerWithTimeInterval_repeats_block(timing.interval.as_secs_f64(), true, &block)
    };
    timer.setFireDate(&NSDate::dateWithTimeIntervalSinceNow(
        timing.delay.as_secs_f64(),
    ));
    unsafe { NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes) };
    TIMER.set(Some(timer));
}

fn apply(change: RepeatChange) {
    match change {
        RepeatChange::Start => start_timer(RepeatTiming::IPADOS),
        RepeatChange::Stop => stop_timer(),
        RepeatChange::Keep => {}
    }
}

pub(crate) fn tap(id: WindowId, key: NamedKey) {
    let event = KeyEvent {
        key: Key::Named(key),
        modifiers: Modifiers::NONE,
        repeat: false,
    };
    input(id, InputEvent::KeyDown(event));
    input(id, InputEvent::KeyUp(event));
}

pub(crate) fn shortcut(id: WindowId, letter: char) {
    chord(id, letter, Modifiers::LOGO);
}

pub(crate) fn chord(id: WindowId, letter: char, modifiers: Modifiers) {
    let event = KeyEvent {
        key: Key::Char(letter),
        modifiers,
        repeat: false,
    };
    input(id, InputEvent::KeyDown(event));
    input(id, InputEvent::KeyUp(event));
}

pub(crate) fn released_all(windows: &[WindowId]) {
    apply(REPEAT.with_borrow_mut(KeyRepeat::clear));
    let held = HELD.replace(HeldModifiers::NONE);
    if held.modifiers() != Modifiers::NONE {
        for id in windows {
            input(*id, InputEvent::ModifiersChanged(Modifiers::NONE));
        }
    }
}

fn pressed(id: WindowId, key: &UIKey, typing: Typing) -> (Option<Repeated>, bool) {
    let Some(event) = key_event(key) else {
        return (None, false);
    };
    let repeated = |text| {
        Some(Repeated {
            window: id,
            usage: usage_of(key),
            event,
            text,
        })
    };
    match (keys::route(&event), typing) {
        (Route::Command, Typing::TextSystem)
            if event.key == Key::Char('a') && event.modifiers == Modifiers::LOGO =>
        {
            crate::window::select_text(id);
            (None, false)
        }
        (Route::Command, _) | (Route::Erase, Typing::App) => {
            input(id, InputEvent::KeyDown(event));
            (repeated(None), false)
        }
        (Route::Text, Typing::App) => {
            input(id, InputEvent::KeyDown(event));
            let text = Some(key.characters().to_string())
                .filter(|text| !text.is_empty() && !text.chars().any(char::is_control));
            if let Some(text) = &text {
                input(id, InputEvent::TextInput { text: text.clone() });
            }
            (repeated(text), false)
        }
        (Route::Text, Typing::TextSystem) => {
            input(id, InputEvent::KeyDown(event));
            (None, true)
        }
        (Route::Erase, Typing::TextSystem) => (None, true),
    }
}

pub(crate) fn began(
    id: WindowId,
    presses: &NSSet<UIPress>,
    typing: Typing,
) -> Retained<NSSet<UIPress>> {
    let mut unclaimed = Vec::new();
    for press in presses {
        let Some(key) = press.key(crate::window::marker()) else {
            unclaimed.push(press);
            continue;
        };
        let usage = key.keyCode().0;
        hardware(id, usage_of(&key), KeyChange::Down);
        if keys::modifier_of(usage).is_some() {
            hold(id, |held| held.pressed(usage));
            continue;
        }
        hold(id, |held| held.reconciled(modifiers(key.modifierFlags())));
        let (repeated, passed_on) = pressed(id, &key, typing);
        apply(REPEAT.with_borrow_mut(|repeat| repeat.press(usage, repeated)));
        if passed_on {
            unclaimed.push(press);
        }
    }
    NSSet::from_retained_slice(&unclaimed)
}

pub(crate) fn ended(id: WindowId, presses: &NSSet<UIPress>) -> Retained<NSSet<UIPress>> {
    let mut unclaimed = Vec::new();
    for press in presses {
        if let Some(key) = press.key(crate::window::marker()) {
            let usage = key.keyCode().0;
            hardware(id, usage_of(&key), KeyChange::Up);
            match keys::modifier_of(usage) {
                Some(_) => hold(id, |held| held.released(usage)),
                None => {
                    apply(REPEAT.with_borrow_mut(|repeat| repeat.release(usage)));
                    if let Some(event) = key_event(&key) {
                        input(id, InputEvent::KeyUp(event));
                    }
                }
            }
        }
        unclaimed.push(press);
    }
    NSSet::from_retained_slice(&unclaimed)
}
