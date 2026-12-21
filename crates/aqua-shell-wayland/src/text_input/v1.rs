use super::{TextInputEvent, TextInputState};
use crate::input::keys;
use crate::looping::emit;
use crate::state::Shell;
use aqua_core::{InputEvent, KeyEvent, Modifiers, PreeditClause, PreeditUnderline, TextPurpose};
use aqua_protocol::{ImeTraits, WindowId};
use aqua_shell::ShellEvent;
use wayland_client::protocol::{wl_seat::WlSeat, wl_surface::WlSurface};
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};
use wayland_protocols::wp::text_input::zv1::client::zwp_text_input_v1::{
    ContentHint, ContentPurpose, Event, PreeditStyle, ZwpTextInputV1,
};
use xkbcommon::xkb::Keysym;

fn content_type(traits: ImeTraits) -> (ContentHint, ContentPurpose) {
    let (mut hint, purpose) = match traits.purpose {
        TextPurpose::Plain => (ContentHint::None, ContentPurpose::Normal),
        TextPurpose::Prose => (
            ContentHint::AutoCompletion
                | ContentHint::AutoCorrection
                | ContentHint::AutoCapitalization,
            ContentPurpose::Normal,
        ),
        TextPurpose::Email => (ContentHint::Latin, ContentPurpose::Email),
        TextPurpose::Username => (ContentHint::Latin, ContentPurpose::Normal),
        TextPurpose::Phone => (ContentHint::None, ContentPurpose::Phone),
        TextPurpose::OneTimeCode => (ContentHint::None, ContentPurpose::Digits),
        TextPurpose::Password => (
            ContentHint::HiddenText | ContentHint::SensitiveData,
            ContentPurpose::Password,
        ),
        TextPurpose::Url => (ContentHint::Latin, ContentPurpose::Url),
    };
    if traits.multiline {
        hint |= ContentHint::Multiline;
    }
    (hint, purpose)
}

fn underline(style: WEnum<PreeditStyle>) -> PreeditUnderline {
    match style {
        WEnum::Value(PreeditStyle::None) => PreeditUnderline::None,
        WEnum::Value(PreeditStyle::Active | PreeditStyle::Highlight | PreeditStyle::Selection) => {
            PreeditUnderline::Thick
        }
        WEnum::Value(PreeditStyle::Inactive) => PreeditUnderline::Dotted,
        WEnum::Value(PreeditStyle::Incorrect) => PreeditUnderline::Squiggly,
        _ => PreeditUnderline::Thin,
    }
}

#[derive(Default)]
struct Pending {
    clauses: Vec<PreeditClause>,
    cursor: Option<usize>,
    delete: Option<(i32, u32)>,
    selection: Option<(i32, i32)>,
}

enum Focus {
    None,
    Ready(WlSurface),
    Requested(WlSurface),
    Active(WlSurface),
}

pub(super) struct Input {
    proxy: ZwpTextInputV1,
    seat: WlSeat,
    focus: Focus,
    pending: Pending,
    modifiers: Vec<Modifiers>,
}

impl Input {
    pub(super) fn new(proxy: ZwpTextInputV1, seat: WlSeat) -> Self {
        Self {
            proxy,
            seat,
            focus: Focus::None,
            pending: Pending::default(),
            modifiers: Vec::new(),
        }
    }

    pub(super) fn focus(&mut self, surface: WlSurface) {
        self.focus = Focus::Ready(surface);
    }

    pub(super) fn blur(&mut self) {
        self.disable();
        self.focus = Focus::None;
    }

    pub(super) fn enable(&mut self, state: &TextInputState) {
        self.disable();
        let Focus::Ready(surface) = &self.focus else {
            unreachable!("only a focused Wayland input can activate");
        };
        self.proxy.activate(&self.seat, surface);
        self.focus = Focus::Requested(surface.clone());
        self.proxy.show_input_panel();
        self.update(state);
    }

    pub(super) fn update(&self, state: &TextInputState) {
        let (hint, purpose) = content_type(state.traits);
        self.proxy.set_content_type(hint, purpose);
        if let Some(surrounding) = &state.surrounding
            && state.traits.purpose != TextPurpose::Password
        {
            self.proxy.set_surrounding_text(
                surrounding.text.clone(),
                surrounding.cursor,
                surrounding.anchor,
            );
        }
        if let Some(rect) = state.cursor {
            self.proxy
                .set_cursor_rectangle(rect.x, rect.y, rect.width, rect.height);
        }
    }

    pub(super) fn disable(&mut self) {
        if let Focus::Active(surface) | Focus::Requested(surface) = &self.focus {
            self.proxy.reset();
            self.proxy.hide_input_panel();
            self.proxy.deactivate(&self.seat);
            self.focus = Focus::Ready(surface.clone());
        }
        self.pending = Pending::default();
        self.modifiers.clear();
    }

    pub(super) fn commit(&self, serial: u32) {
        if matches!(self.focus, Focus::Requested(_) | Focus::Active(_)) {
            self.proxy.commit_state(serial);
        }
    }

    fn key(&self, window: WindowId, sym: u32, state: u32, flags: u32) {
        let modifiers = self
            .modifiers
            .iter()
            .enumerate()
            .filter(|(i, _)| flags & (1 << i) != 0)
            .fold(Modifiers::NONE, |mask, (_, modifier)| mask.union(*modifier));
        let event = KeyEvent {
            key: keys::resolve(Keysym::new(sym)),
            modifiers,
            repeat: false,
        };
        match state {
            1 => emit(window, ShellEvent::Input(InputEvent::KeyDown(event))),
            0 => emit(window, ShellEvent::Input(InputEvent::KeyUp(event))),
            _ => {}
        }
    }

    fn event(&mut self, window: WindowId, event: Event) -> Option<TextInputEvent> {
        match event {
            Event::Enter { surface } => {
                if matches!(&self.focus, Focus::Requested(expected) if *expected == surface) {
                    self.focus = Focus::Active(surface);
                }
            }
            Event::Leave => {
                if let Focus::Active(surface) = &self.focus {
                    self.focus = Focus::Ready(surface.clone());
                    self.pending = Pending::default();
                    return Some(TextInputEvent::Left);
                }
            }
            Event::ModifiersMap { map } => {
                self.modifiers = map
                    .split(|byte| *byte == 0)
                    .take(32)
                    .map(|name| match name {
                        b"Shift" => Modifiers::SHIFT,
                        b"Control" => Modifiers::CONTROL,
                        b"Mod1" => Modifiers::ALT,
                        b"Mod4" => Modifiers::LOGO,
                        _ => Modifiers::NONE,
                    })
                    .collect();
            }
            _ if !matches!(self.focus, Focus::Active(_)) => {}
            Event::PreeditStyling {
                index,
                length,
                style,
            } => {
                self.pending.clauses.push(PreeditClause {
                    range: index as usize..index.saturating_add(length) as usize,
                    underline: underline(style),
                });
            }
            Event::PreeditCursor { index } => {
                self.pending.cursor = (index >= 0).then_some(index as usize);
            }
            Event::PreeditString {
                serial,
                text,
                commit,
            } => {
                return Some(TextInputEvent::PreeditV1 {
                    serial,
                    text,
                    commit,
                    cursor: self.pending.cursor.take(),
                    clauses: std::mem::take(&mut self.pending.clauses),
                });
            }
            Event::CursorPosition { index, anchor } => {
                self.pending.selection = Some((index, anchor))
            }
            Event::DeleteSurroundingText { index, length } => {
                self.pending.delete = (length > 0).then_some((index, length))
            }
            Event::CommitString { serial, text } => {
                return Some(TextInputEvent::CommitV1 {
                    serial,
                    text,
                    delete: self.pending.delete.take(),
                    selection: self.pending.selection.take(),
                });
            }
            Event::Keysym {
                sym,
                state,
                modifiers,
                ..
            } => self.key(window, sym, state, modifiers),
            _ => {}
        }
        None
    }
}

impl Dispatch<ZwpTextInputV1, ()> for Shell {
    fn event(
        state: &mut Self,
        proxy: &ZwpTextInputV1,
        event: Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let transport = &mut state.text_input;
        if let (Some(window), Some(super::Input::V1(input))) =
            (transport.focus, &mut transport.proxy)
            && &input.proxy == proxy
            && let Some(event) = input.event(window, event)
        {
            transport.push(window, event);
        }
    }
}
