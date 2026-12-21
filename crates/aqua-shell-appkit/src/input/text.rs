use crate::looping::emit;
use crate::state::SharedClient;
use crate::text_input::{Insertion, Utf16Range};
use crate::view::AquaView;
use aqua_core::{InputEvent, PreeditClause, TextPurpose};
use aqua_protocol::WindowId;
use aqua_shell::ShellEvent;
use aqua_shell_apple::marked;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, DefinedClass};
use objc2_app_kit::{
    NSAllRomanInputSourcesLocaleIdentifier, NSMarkedClauseSegmentAttributeName, NSTextInputContext,
    NSTextInputTraitType, NSUnderlineStyleAttributeName,
};
use objc2_foundation::{
    NSArray, NSAttributedString, NSAttributedStringKey, NSNotFound, NSPoint, NSRange,
    NSRangePointer, NSRect, NSSize, NSString, NSUInteger,
};
use std::cell::RefCell;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn EnableSecureEventInput() -> i32;
    fn DisableSecureEventInput() -> i32;
}

#[derive(Default)]
struct SecureInput {
    fields: Vec<WindowId>,
    held: bool,
}

thread_local! {
    static SECURE: RefCell<SecureInput> = RefCell::new(SecureInput::default());
}

fn is_key(window: WindowId) -> bool {
    crate::state::window(window, |window| window.native.isKeyWindow()).unwrap_or(false)
}

pub(crate) fn hold_secure_input(window: WindowId, secure: bool) {
    SECURE.with_borrow_mut(|input| {
        input.fields.retain(|field| *field != window);
        if secure {
            input.fields.push(window);
        }
    });
    reconcile_secure_input();
}

pub(crate) fn reconcile_secure_input() {
    SECURE.with_borrow_mut(|input| {
        let wanted = input.fields.iter().any(|field| is_key(*field));
        if wanted == input.held {
            return;
        }
        let status = match wanted {
            true => unsafe { EnableSecureEventInput() },
            false => unsafe { DisableSecureEventInput() },
        };
        match status {
            0 => input.held = wanted,
            status => eprintln!(
                "aqua: secure event input could not be {}: OSStatus {status}",
                match wanted {
                    true => "enabled",
                    false => "disabled",
                }
            ),
        }
    });
}

pub(crate) fn restrict_input_sources(context: &NSTextInputContext, secure: bool) {
    let roman = match secure {
        true => Some(NSArray::from_slice(&[unsafe {
            NSAllRomanInputSourcesLocaleIdentifier
        }])),
        false => None,
    };
    context.setAllowedInputSourceLocales(roman.as_deref());
}

fn string_of(object: &AnyObject) -> String {
    match (
        object.downcast_ref::<NSAttributedString>(),
        object.downcast_ref::<NSString>(),
    ) {
        (Some(attributed), _) => attributed.string().to_string(),
        (None, Some(plain)) => plain.to_string(),
        (None, None) => {
            unreachable!("NSTextInputClient receives an NSString or NSAttributedString")
        }
    }
}

fn clauses_of(object: &AnyObject) -> Vec<PreeditClause> {
    object
        .downcast_ref::<NSAttributedString>()
        .map_or_else(Vec::new, |attributed| {
            marked::clauses(
                attributed,
                unsafe { NSUnderlineStyleAttributeName },
                Some(unsafe { NSMarkedClauseSegmentAttributeName }),
            )
        })
}

pub(crate) fn marked_attributes() -> Retained<NSArray<NSAttributedStringKey>> {
    NSArray::from_slice(&unsafe {
        [
            NSUnderlineStyleAttributeName,
            NSMarkedClauseSegmentAttributeName,
        ]
    })
}

fn client(view: &AquaView) -> Option<SharedClient> {
    crate::state::window(view.id(), |window| window.text_client.clone()).flatten()
}

fn not_found() -> NSRange {
    NSRange::new(NSNotFound as NSUInteger, 0)
}

fn range_of(range: NSRange) -> Option<Utf16Range> {
    (range.location != NSNotFound as NSUInteger).then_some(Utf16Range {
        start: range.location,
        len: range.length,
    })
}

fn ns_range(range: Option<Utf16Range>) -> NSRange {
    range.map_or_else(not_found, |range| NSRange::new(range.start, range.len))
}

fn write_actual(actual: NSRangePointer, range: NSRange) {
    if !actual.is_null() {
        unsafe { actual.write(range) };
    }
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

fn typed(view: &AquaView, text: &str) {
    let mut pass = view.ivars().pass.borrow_mut();
    match pass.as_mut() {
        Some(pass) => pass.inserted.get_or_insert_with(String::new).push_str(text),
        None => {
            let typed = aqua_shell::input::control_free(text);
            if !typed.is_empty() {
                emit(
                    view.id(),
                    ShellEvent::Input(InputEvent::TextInput { text: typed }),
                );
            }
        }
    }
}

pub(crate) fn insert(view: &AquaView, string: &AnyObject, replacement: NSRange) {
    let text = string_of(string);
    let insertion = match client(view) {
        Some(client) => client
            .borrow_mut()
            .insert_text(&text, range_of(replacement)),
        None => {
            view.ivars().marked.replace(None);
            Insertion::Typed
        }
    };
    match insertion {
        Insertion::Typed => typed(view, &text),
        Insertion::Taken => {
            if let Some(pass) = view.ivars().pass.borrow_mut().as_mut() {
                pass.taken = true;
            }
        }
    }
}

pub(crate) fn command(view: &AquaView) {
    if let Some(pass) = view.ivars().pass.borrow_mut().as_mut() {
        pass.command = true;
    }
}

pub(crate) fn set_marked(
    view: &AquaView,
    string: &AnyObject,
    selected: NSRange,
    replacement: NSRange,
) {
    let text = string_of(string);
    if let Some(pass) = view.ivars().pass.borrow_mut().as_mut() {
        pass.composed = true;
    }
    match client(view) {
        Some(client) => {
            let selected = range_of(selected).unwrap_or(Utf16Range {
                start: utf16_len(&text),
                len: 0,
            });
            client.borrow_mut().set_marked_text(
                &text,
                clauses_of(string),
                selected,
                range_of(replacement),
            );
        }
        None => {
            view.ivars()
                .marked
                .replace((!text.is_empty()).then_some(text));
        }
    }
}

pub(crate) fn unmark(view: &AquaView) {
    match client(view) {
        Some(client) => client.borrow_mut().unmark_text(),
        None => {
            view.ivars().marked.replace(None);
        }
    }
}

pub(crate) fn selected_range(view: &AquaView) -> NSRange {
    client(view).map_or_else(not_found, |client| {
        ns_range(client.borrow().selected_range())
    })
}

pub(crate) fn marked_range(view: &AquaView) -> NSRange {
    match client(view) {
        Some(client) => ns_range(client.borrow().marked_range()),
        None => view
            .ivars()
            .marked
            .borrow()
            .as_deref()
            .map_or_else(not_found, |marked| NSRange::new(0, utf16_len(marked))),
    }
}

pub(crate) fn key_pressed(view: &AquaView) {
    if let Some(client) = client(view) {
        client.borrow_mut().key_pressed();
    }
}

pub(crate) fn deactivated(view: &AquaView) {
    if let Some(client) = client(view) {
        client.borrow_mut().deactivated();
    }
}

pub(crate) fn has_marked(view: &AquaView) -> bool {
    match client(view) {
        Some(client) => client.borrow().marked_range().is_some(),
        None => view.ivars().marked.borrow().is_some(),
    }
}

pub(crate) fn attributed_substring(
    view: &AquaView,
    range: NSRange,
    actual: NSRangePointer,
) -> Option<Retained<NSAttributedString>> {
    let requested = range_of(range)?;
    let (text, covered) = client(view)?.borrow().attributed_substring(requested)?;
    write_actual(actual, ns_range(Some(covered)));
    Some(NSAttributedString::initWithString(
        NSAttributedString::alloc(),
        &NSString::from_str(&text),
    ))
}

fn caret_on_screen(view: &AquaView) -> NSRect {
    let local = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0));
    let in_window = view.convertRect_toView(local, None);
    view.window()
        .map_or(in_window, |window| window.convertRectToScreen(in_window))
}

pub(crate) fn first_rect(view: &AquaView, range: NSRange, actual: NSRangePointer) -> NSRect {
    let answer = range_of(range).and_then(|requested| {
        client(view).and_then(|client| client.borrow().first_rect(requested))
    });
    match answer {
        Some((rect, covered)) => {
            write_actual(actual, ns_range(Some(covered)));
            NSRect::new(
                NSPoint::new(rect.x, rect.y),
                NSSize::new(rect.width, rect.height),
            )
        }
        None => {
            write_actual(actual, range);
            caret_on_screen(view)
        }
    }
}

pub(crate) fn character_index(view: &AquaView, point: NSPoint) -> NSUInteger {
    client(view)
        .and_then(|client| client.borrow().character_index((point.x, point.y)))
        .unwrap_or(NSNotFound as NSUInteger)
}

pub(crate) fn assistance(view: &AquaView) -> NSTextInputTraitType {
    let purpose = client(view).map(|client| client.borrow().traits().purpose);
    match purpose {
        Some(
            TextPurpose::Plain
            | TextPurpose::Email
            | TextPurpose::Username
            | TextPurpose::Phone
            | TextPurpose::OneTimeCode
            | TextPurpose::Password
            | TextPurpose::Url,
        ) => NSTextInputTraitType::No,
        Some(TextPurpose::Prose) | None => NSTextInputTraitType::Default,
    }
}
