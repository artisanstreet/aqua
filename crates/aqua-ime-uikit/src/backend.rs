use std::cell::RefCell;
use std::rc::Rc;

use aqua_core::{Point, PreeditClause, Rect};
use aqua_ime_appkit::model::{Effect, Erased, Inserted, MarkedText, Refusal, Session};
use aqua_protocol::{ImeBackend, ImeCommand, ImeEvent, ImeTraits, Utf16Range as Units};
use aqua_shell_apple::looping::nudge;
use aqua_shell_uikit::{Deletion, Insertion, TextInputClient, Utf16Range, ViewRect, Window};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UiKitImeError {
    #[error("{0}")]
    Unsupported(&'static str),
}

fn units(value: usize) -> u32 {
    u32::try_from(value).expect("invariant: UIKit text offsets fit the UTF-16 document")
}

fn protocol(range: Utf16Range) -> Units {
    Units::new(units(range.start), units(range.end()))
}

fn shell(range: Units) -> Utf16Range {
    Utf16Range {
        start: range.start as usize,
        len: range.len() as usize,
    }
}

fn view_rect(rect: Rect) -> ViewRect {
    ViewRect {
        x: f64::from(rect.x),
        y: f64::from(rect.y),
        width: f64::from(rect.w),
        height: f64::from(rect.h),
    }
}

struct Client {
    session: Rc<RefCell<Session>>,
}

impl Client {
    fn push<T>(&self, change: impl FnOnce(&mut Session) -> T) -> T {
        let mut session = self.session.borrow_mut();
        let result = change(&mut session);
        if session.has_events() {
            nudge();
        }
        result
    }
}

impl TextInputClient for Client {
    fn traits(&self) -> ImeTraits {
        self.session
            .borrow()
            .document()
            .map(|document| document.traits)
            .unwrap_or_default()
    }

    fn area(&self) -> ViewRect {
        self.session
            .borrow()
            .document()
            .map(|document| view_rect(document.geometry.clip))
            .unwrap_or_default()
    }

    fn document_len(&self) -> usize {
        self.session.borrow().total_len() as usize
    }

    fn text(&self, range: Utf16Range) -> String {
        self.session
            .borrow()
            .attributed_substring(protocol(range))
            .map(|(text, _)| text)
            .unwrap_or_default()
    }

    fn selected_range(&self) -> Utf16Range {
        self.session
            .borrow()
            .selected_range()
            .map_or(Utf16Range { start: 0, len: 0 }, shell)
    }

    fn marked_range(&self) -> Option<Utf16Range> {
        self.session.borrow().marked_range().map(shell)
    }

    fn select(&mut self, range: Utf16Range) {
        self.push(|session| session.select(protocol(range)));
    }

    fn set_marked_text(&mut self, text: &str, clauses: Vec<PreeditClause>, selected: Utf16Range) {
        let marked = MarkedText {
            text: text.to_owned(),
            clauses,
        };
        self.push(|session| session.set_marked_text(marked, protocol(selected), None));
    }

    fn unmark_text(&mut self) {
        self.push(Session::unmark_text);
    }

    fn insert_text(&mut self, text: &str, replacement: Option<Utf16Range>) -> Insertion {
        match self.push(|session| {
            session.key_pressed();
            session.insert_text(text, replacement.map(protocol))
        }) {
            Inserted::Typed => Insertion::Typed,
            Inserted::Taken => Insertion::Taken,
        }
    }

    fn delete_backward(&mut self) -> Deletion {
        match self.push(Session::erase_backward) {
            Erased::Key => Deletion::Key,
            Erased::Taken => Deletion::Taken,
        }
    }

    fn caret_rect(&self, offset: usize) -> Option<ViewRect> {
        self.session.borrow().caret(units(offset)).map(view_rect)
    }

    fn line_rects(&self, range: Utf16Range) -> Vec<ViewRect> {
        self.session
            .borrow()
            .line_rects(protocol(range))
            .into_iter()
            .map(view_rect)
            .collect()
    }

    fn closest_offset(&self, (x, y): (f64, f64)) -> usize {
        self.session
            .borrow()
            .nearest(Point::new(x as f32, y as f32))
            .unwrap_or(0) as usize
    }

    fn offset_on_next_line(&self, offset: usize, lines: isize) -> usize {
        let lines = i32::try_from(lines).unwrap_or(i32::MAX);
        self.session
            .borrow()
            .line_step(units(offset), lines)
            .map_or(offset, |offset| offset as usize)
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Content {
    text: String,
    window_start: u32,
    selected: Option<Units>,
    marked: Option<Units>,
}

enum Difference {
    None,
    Selection,
    Text,
}

impl Content {
    fn of(session: &Session) -> Option<Self> {
        session.document().map(|document| Self {
            text: document.text.clone(),
            window_start: document.window_start,
            selected: session.selected_range(),
            marked: session.marked_range(),
        })
    }
}

fn difference(before: Option<&Content>, after: Option<&Content>) -> Difference {
    match (before, after) {
        (Some(before), Some(after)) if before == after => Difference::None,
        (Some(before), Some(after))
            if before.text == after.text
                && before.window_start == after.window_start
                && before.marked == after.marked =>
        {
            Difference::Selection
        }
        (Some(_), Some(_)) => Difference::Text,
        (None, _) | (_, None) => Difference::None,
    }
}

pub struct UiKitIme {
    window: Window,
    session: Rc<RefCell<Session>>,
}

impl UiKitIme {
    #[must_use]
    pub fn new(window: Window) -> UiKitIme {
        UiKitIme {
            window,
            session: Rc::new(RefCell::new(Session::new())),
        }
    }
}

impl ImeBackend for UiKitIme {
    type Error = UiKitImeError;

    fn command(&mut self, command: ImeCommand) -> Result<(), UiKitImeError> {
        let before = Content::of(&self.session.borrow());
        let traits = |session: &Session| session.document().map(|document| document.traits);
        let typed = traits(&self.session.borrow());
        let effects =
            self.session
                .borrow_mut()
                .command(command)
                .map_err(|refusal| match refusal {
                    Refusal::Reconversion => {
                        UiKitImeError::Unsupported("reconversion is started by the keyboard")
                    }
                })?;
        for effect in &effects {
            match effect {
                Effect::Install => self.window.set_text_input_client(Some(Box::new(Client {
                    session: self.session.clone(),
                }))),
                Effect::Remove => self.window.set_text_input_client(None),
                Effect::Discard | Effect::Invalidate | Effect::Secure(_) => {}
            }
        }
        let after = Content::of(&self.session.borrow());
        match difference(before.as_ref(), after.as_ref()) {
            Difference::None => self.window.text_moved(),
            Difference::Selection => self.window.selection_changed(),
            Difference::Text => self.window.text_changed(),
        }
        let now = traits(&self.session.borrow());
        if typed.is_some() && now.is_some() && typed != now {
            self.window.text_traits_changed();
        }
        if self.session.borrow().has_events() {
            self.window.waker().wake();
        }
        Ok(())
    }

    fn drain(&mut self, out: &mut Vec<ImeEvent>) {
        self.session.borrow_mut().drain(out);
    }
}
