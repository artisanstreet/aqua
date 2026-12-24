use std::ops::Range;

use aqua_core::{ImeEvent as Composition, TextPurpose};
use aqua_protocol::{ImeCommand, ImeDocument, ImeEvent, ImeTraits, Utf16Range};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FieldState {
    pub(crate) value: String,
    pub(crate) selection: Utf16Range,
    pub(crate) reversed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub(crate) struct Refused(pub(crate) &'static str);

#[derive(Debug, Clone, PartialEq)]
struct Composing {
    before: Vec<u16>,
    replaced: Utf16Range,
    displayed: Option<Preedit>,
}

#[derive(Debug, Clone, PartialEq)]
struct Preedit {
    marked: String,
    cursor: (usize, usize),
}

#[derive(Debug, Clone, PartialEq)]
enum Input {
    Idle,
    Composing(Composing),
}

#[derive(Debug, Clone, PartialEq)]
struct Active {
    document: ImeDocument,
    known: FieldState,
    input: Input,
}

#[derive(Debug, Default)]
pub(crate) struct EditSession {
    active: Option<Active>,
    opened: u64,
    events: Vec<ImeEvent>,
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn offset(value: usize) -> u32 {
    u32::try_from(value).expect("invariant: a text field holds fewer than 2^32 code units")
}

fn decoded(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

fn splits_pair(text: &[u16], at: usize) -> bool {
    at > 0
        && at < text.len()
        && (0xD800..0xDC00).contains(&text[at - 1])
        && (0xDC00..0xE000).contains(&text[at])
}

fn common_suffix(old: &[u16], new: &[u16], limit: usize) -> usize {
    old.iter()
        .rev()
        .zip(new.iter().rev())
        .take(limit)
        .take_while(|(a, b)| a == b)
        .count()
}

struct Difference {
    replaced: Range<usize>,
    inserted: Range<usize>,
}

fn difference(old: &[u16], new: &[u16], caret: usize) -> Option<Difference> {
    if old == new {
        return None;
    }
    let after_caret = common_suffix(old, new, new.len().saturating_sub(caret));
    let shared = old.len().min(new.len()) - after_caret;
    let mut prefix = old
        .iter()
        .zip(new)
        .take(shared)
        .take_while(|(a, b)| a == b)
        .count();
    while splits_pair(old, prefix) || splits_pair(new, prefix) {
        prefix -= 1;
    }
    let mut suffix = common_suffix(old, new, old.len().min(new.len()) - prefix);
    while splits_pair(old, old.len() - suffix) || splits_pair(new, new.len() - suffix) {
        suffix -= 1;
    }
    Some(Difference {
        replaced: prefix..old.len() - suffix,
        inserted: prefix..new.len() - suffix,
    })
}

fn field_of(document: &ImeDocument) -> FieldState {
    let length = offset(document.text.encode_utf16().count());
    let local = |at: u32| at.saturating_sub(document.window_start).min(length);
    FieldState {
        value: document.text.clone(),
        selection: Utf16Range::new(
            local(document.selection.start),
            local(document.selection.end),
        ),
        reversed: document.selection_reversed,
    }
}

impl Active {
    fn absolute(&self, range: Utf16Range) -> Utf16Range {
        Utf16Range::new(
            range.start + self.document.window_start,
            range.end + self.document.window_start,
        )
    }

    fn select(&mut self, selection: Utf16Range, reversed: bool) -> Option<ImeEvent> {
        let reversed = reversed && !selection.is_empty();
        if self.known.selection == selection && self.known.reversed == reversed {
            return None;
        }
        self.known.selection = selection;
        self.known.reversed = reversed;
        Some(ImeEvent::Select {
            range: self.absolute(selection),
            reversed,
        })
    }

    fn edit(&mut self, field: FieldState) -> Vec<ImeEvent> {
        let (old, new) = (units(&self.known.value), units(&field.value));
        let change = difference(&old, &new, field.selection.end as usize).map(|change| {
            let range = Utf16Range::new(offset(change.replaced.start), offset(change.replaced.end));
            let text = decoded(&new[change.inserted.clone()]);
            let caret = offset(change.inserted.end);
            let typed = range == self.known.selection && !text.is_empty();
            self.known = FieldState {
                value: field.value.clone(),
                selection: Utf16Range::new(caret, caret),
                reversed: false,
            };
            match typed {
                true => ImeEvent::Composition(Composition::Commit { text }),
                false => ImeEvent::Replace {
                    range: self.absolute(range),
                    text,
                },
            }
        });
        let selected = self.select(field.selection, field.reversed);
        change.into_iter().chain(selected).collect()
    }
}

impl Composing {
    fn marked<'a>(&self, value: &'a [u16]) -> &'a [u16] {
        let start = (self.replaced.start as usize).min(value.len());
        let after = self.before.len() - self.replaced.end as usize;
        let end = value.len().saturating_sub(after).max(start);
        &value[start..end]
    }

    fn display(&mut self, next: Preedit) -> Option<ImeEvent> {
        if self.displayed.as_ref() == Some(&next) {
            return None;
        }
        let event = ImeEvent::Composition(Composition::Update {
            clauses: Vec::new(),
            marked: next.marked.clone(),
            cursor: Some(next.cursor),
        });
        self.displayed = Some(next);
        Some(event)
    }

    fn update(&mut self, field: &FieldState) -> Option<ImeEvent> {
        let value = units(&field.value);
        let marked = self.marked(&value);
        let byte = |at: u32| {
            let within = at.saturating_sub(self.replaced.start) as usize;
            decoded(&marked[..within.min(marked.len())]).len()
        };
        self.display(Preedit {
            marked: decoded(marked),
            cursor: (byte(field.selection.start), byte(field.selection.end)),
        })
    }
}

fn recomposed(field: &FieldState, data: &str) -> Utf16Range {
    let (value, data) = (units(&field.value), units(data));
    let selection = field.selection;
    if data.is_empty() || !selection.is_empty() {
        return selection;
    }
    let caret = selection.end as usize;
    (caret.saturating_sub(data.len())..=caret)
        .rev()
        .find(|start| value.get(*start..start + data.len()) == Some(data.as_slice()))
        .map_or(selection, |start| {
            Utf16Range::new(offset(start), offset(start + data.len()))
        })
}

impl EditSession {
    pub(crate) fn command(&mut self, command: ImeCommand) -> Result<(), Refused> {
        match (command, &mut self.active) {
            (ImeCommand::Enable(document), _) => {
                self.opened += 1;
                self.active = Some(Active {
                    known: field_of(&document),
                    document,
                    input: Input::Idle,
                });
            }
            (ImeCommand::Update(document), Some(active)) => {
                if active.input == Input::Idle {
                    active.known = field_of(&document);
                }
                active.document = document;
            }
            (ImeCommand::Disable, active) => *active = None,
            (ImeCommand::CommitComposition, Some(active)) => {
                if let Input::Composing(composing) =
                    std::mem::replace(&mut active.input, Input::Idle)
                {
                    let value = units(&active.known.value);
                    let text = decoded(composing.marked(&value));
                    self.events
                        .push(ImeEvent::Composition(Composition::Commit { text }));
                }
            }
            (ImeCommand::CancelComposition, Some(active)) => {
                if active.input != Input::Idle {
                    active.input = Input::Idle;
                    self.events.push(ImeEvent::Composition(Composition::Cancel));
                }
            }
            (ImeCommand::Reconvert, _) => {
                return Err(Refused("browsers cannot reconvert committed text"));
            }
            (
                ImeCommand::Update(_)
                | ImeCommand::CommitComposition
                | ImeCommand::CancelComposition,
                None,
            ) => {}
        }
        Ok(())
    }

    pub(crate) fn drain(&mut self, out: &mut Vec<ImeEvent>) {
        out.append(&mut self.events);
    }

    pub(crate) fn opened(&self) -> Option<(u64, ImeTraits)> {
        self.active
            .as_ref()
            .map(|active| (self.opened, active.document.traits))
    }

    pub(crate) fn is_composing(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|active| active.input != Input::Idle)
    }

    pub(crate) fn settle(&mut self) -> Option<FieldState> {
        let active = self
            .active
            .as_mut()
            .filter(|active| active.input == Input::Idle && self.events.is_empty())?;
        active.known = field_of(&active.document);
        Some(active.known.clone())
    }

    pub(crate) fn compose(&mut self, field: FieldState, data: &str) {
        let Some(active) = self.active.as_mut() else {
            return;
        };
        let replaced = recomposed(&field, data);
        let mut events = active.edit(field);
        events.extend(active.select(replaced, false));
        events.push(ImeEvent::Composition(Composition::Start));
        active.input = Input::Composing(Composing {
            before: units(&active.known.value),
            replaced,
            displayed: None,
        });
        self.events.extend(events);
    }

    pub(crate) fn preedit(&mut self, marked: String) {
        if let Some(Active {
            input: Input::Composing(composing),
            ..
        }) = &mut self.active
        {
            let cursor = (marked.len(), marked.len());
            self.events
                .extend(composing.display(Preedit { marked, cursor }));
        }
    }

    pub(crate) fn before_edit(&mut self, field: FieldState) {
        if !self.is_composing() {
            self.selected(field);
        }
    }

    pub(crate) fn changed(&mut self, field: FieldState) {
        let Some(active) = self.active.as_mut() else {
            return;
        };
        match &mut active.input {
            Input::Idle => {
                let events = active.edit(field);
                self.events.extend(events);
            }
            Input::Composing(composing) => {
                let update = composing.update(&field);
                active.known = field;
                self.events.extend(update);
            }
        }
    }

    pub(crate) fn finish(&mut self, field: FieldState) {
        self.end_composition(field, None);
    }

    pub(crate) fn end_composition(&mut self, field: FieldState, committed: Option<String>) {
        let Some(active) = self.active.as_mut() else {
            return;
        };
        let Input::Composing(composing) = std::mem::replace(&mut active.input, Input::Idle) else {
            return;
        };
        let text = committed.unwrap_or_else(|| decoded(composing.marked(&units(&field.value))));
        let start = composing.replaced.start as usize;
        let end = composing.replaced.end as usize;
        let mut value = composing.before;
        if !text.is_empty() {
            value.splice(start..end, text.encode_utf16());
        }
        let caret = composing.replaced.start + offset(text.encode_utf16().count());
        active.known = FieldState {
            value: decoded(&value),
            selection: Utf16Range::new(caret, caret),
            reversed: false,
        };
        let outcome = match text.is_empty() {
            true => Composition::Cancel,
            false => Composition::Commit { text },
        };
        self.events.push(ImeEvent::Composition(outcome));
        if active.known.value == field.value {
            self.events
                .extend(active.select(field.selection, field.reversed));
        }
    }

    pub(crate) fn selected(&mut self, field: FieldState) {
        let Some(active) = self
            .active
            .as_mut()
            .filter(|active| active.known.value == field.value)
        else {
            return;
        };
        match &mut active.input {
            Input::Idle => self
                .events
                .extend(active.select(field.selection, field.reversed)),
            Input::Composing(composing) if active.known.selection != field.selection => {
                let update = composing.update(&field);
                active.known = field;
                self.events.extend(update);
            }
            Input::Composing(_) => {}
        }
    }
}

pub(crate) fn keyboard_hints(traits: ImeTraits) -> [(&'static str, &'static str); 6] {
    let (inputmode, autocomplete, capitalize, correct) = match traits.purpose {
        TextPurpose::Plain => ("text", "off", "none", "off"),
        TextPurpose::Prose => ("text", "off", "sentences", "on"),
        TextPurpose::Email => ("email", "email", "none", "off"),
        TextPurpose::Username => ("text", "username", "none", "off"),
        TextPurpose::Phone => ("tel", "tel", "none", "off"),
        TextPurpose::OneTimeCode => ("numeric", "one-time-code", "none", "off"),
        TextPurpose::Password => ("text", "current-password", "none", "off"),
        TextPurpose::Url => ("url", "url", "none", "off"),
    };
    [
        ("inputmode", inputmode),
        ("autocomplete", autocomplete),
        ("autocapitalize", capitalize),
        ("autocorrect", correct),
        ("spellcheck", if correct == "on" { "true" } else { "false" }),
        (
            "enterkeyhint",
            if traits.multiline { "enter" } else { "go" },
        ),
    ]
}
