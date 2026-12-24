use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::ptr::NonNull;

use aqua_core::{EditMenu, InputEvent, NamedKey, Point, PreeditClause, TextPurpose};
use aqua_protocol::{ImeTraits, WindowId};
use aqua_shell::ShellEvent;
use aqua_shell_apple::looping::{callback_done, emit};
use aqua_shell_apple::marked;
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{define_class, msg_send, sel, ClassType, DefinedClass, MainThreadOnly};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSAttributedString, NSAttributedStringKey, NSComparisonResult,
    NSDictionary, NSInteger, NSRange, NSSet, NSString,
};
use objc2_ui_kit::{
    NSUnderlineStyleAttributeName, NSWritingDirection, UIInteraction, UIKeyInput, UIKeyboardType,
    UIPress, UIPressesEvent, UIResponder, UIResponderStandardEditActions, UIReturnKeyType,
    UITextAutocapitalizationType, UITextAutocorrectionType, UITextContentType,
    UITextContentTypeEmailAddress, UITextContentTypeOneTimeCode, UITextContentTypePassword,
    UITextContentTypeTelephoneNumber, UITextContentTypeUsername, UITextInput, UITextInputDelegate,
    UITextInputStringTokenizer, UITextInputTokenizer, UITextInputTraits, UITextInteraction,
    UITextInteractionDelegate, UITextInteractionMode, UITextLayoutDirection, UITextPosition,
    UITextRange, UITextSelectionDisplayInteraction, UITextSelectionRect, UITextSpellCheckingType,
    UITextStorageDirection, UIView,
};

use super::client::{Deletion, Insertion, TextInputClient, Utf16Range, ViewRect};
use super::hidden::{HiddenCaret, HiddenHighlight};
use super::position::{offset_of, range_of, selection_rects, AquaTextPosition, AquaTextRange};
use crate::input::keyboard::{self, Typing};
use crate::model::navigation::{Direction, Directions, Navigation};
use crate::state::SharedAccess;

type Delegate = ProtocolObject<dyn UITextInputDelegate>;

const HANDLE_REACH: f64 = 24.0;
const HOLD: std::time::Duration = std::time::Duration::from_millis(400);

fn writing(direction: Direction) -> NSWritingDirection {
    match direction {
        Direction::LeftToRight => NSWritingDirection::LeftToRight,
        Direction::RightToLeft => NSWritingDirection::RightToLeft,
    }
}

#[derive(Clone, Copy)]
struct Touched {
    at: CGPoint,
    selected: Utf16Range,
    since: std::time::Instant,
}

fn reaches(field: CGRect, at: CGPoint, selected: Utf16Range) -> bool {
    let reach = match selected.len {
        0 => 0.0,
        _ => HANDLE_REACH,
    };
    let within = |position: f64, start: f64, length: f64| {
        (start - reach..=start + length + reach).contains(&position)
    };
    within(at.x, field.origin.x, field.size.width)
        && within(at.y, field.origin.y, field.size.height)
}

pub(crate) struct Ivars {
    touched: Cell<Option<Touched>>,
    window: WindowId,
    delegate: RefCell<Option<Weak<AnyObject>>>,
    tokenizer: RefCell<Option<Retained<ProtocolObject<dyn UITextInputTokenizer>>>>,
    editing: Cell<bool>,
    marked_style: RefCell<Option<Retained<marked::Attributes>>>,
    directions: RefCell<Directions>,
}

define_class!(
    #[unsafe(super(UIView, UIResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AquaTextView"]
    #[ivars = Ivars]
    pub(crate) struct AquaTextView;

    unsafe impl NSObjectProtocol for AquaTextView {}

    impl AquaTextView {
        #[unsafe(method(canBecomeFirstResponder))]
        fn can_become_first_responder(&self) -> bool {
            self.client().is_some()
        }

        #[unsafe(method(pressesBegan:withEvent:))]
        fn presses_began(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            let unclaimed = keyboard::began(self.ivars().window, presses, Typing::TextSystem);
            if !unclaimed.is_empty() {
                let _: () =
                    unsafe { msg_send![super(self), pressesBegan: &*unclaimed, withEvent: event] };
            }
            callback_done();
        }

        #[unsafe(method(pressesEnded:withEvent:))]
        fn presses_ended(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            let unclaimed = keyboard::ended(self.ivars().window, presses);
            let _: () =
                unsafe { msg_send![super(self), pressesEnded: &*unclaimed, withEvent: event] };
            callback_done();
        }

        #[unsafe(method(canPerformAction:withSender:))]
        fn can_perform(&self, action: Sel, _sender: Option<&AnyObject>) -> bool {
            let selected = self.ask(|client| client.selected_range().len > 0);
            let filled = self.ask(|client| client.document_len() > 0);
            let secure = self.traits().purpose == TextPurpose::Password;
            match action {
                action if action == sel!(copy:) || action == sel!(cut:) => {
                    selected == Some(true) && !secure
                }
                action if action == sel!(paste:) => crate::clipboard::can_paste(),
                action if action == sel!(selectAll:) => {
                    filled == Some(true) && selected == Some(false)
                }
                _ => false,
            }
        }

        #[unsafe(method(accessibilityElementDidBecomeFocused))]
        fn accessibility_focused(&self) {
            let focused: bool = unsafe { msg_send![self, accessibilityElementIsFocused] };
            if let (true, Some(access)) = (focused, self.access()) {
                access.editing_focused();
            }
        }

        #[unsafe(method_id(accessibilityValue))]
        fn accessibility_value(&self) -> Option<Retained<NSString>> {
            match self.traits().purpose {
                TextPurpose::Password => Some(NSString::from_str(&"\u{2022}".repeat(self.length()))),
                _ => unsafe { msg_send![super(self), accessibilityValue] },
            }
        }
    }

    unsafe impl UIResponderStandardEditActions for AquaTextView {
        #[unsafe(method(copy:))]
        fn copy_selection(&self, _sender: Option<&AnyObject>) {
            self.command('c');
        }

        #[unsafe(method(cut:))]
        fn cut_selection(&self, _sender: Option<&AnyObject>) {
            self.command('x');
        }

        #[unsafe(method(paste:))]
        fn paste_clipboard(&self, _sender: Option<&AnyObject>) {
            self.command('v');
        }

        #[unsafe(method(selectAll:))]
        fn select_all(&self, _sender: Option<&AnyObject>) {
            self.select_everything();
        }
    }

    unsafe impl UITextInputTraits for AquaTextView {
        #[unsafe(method(autocapitalizationType))]
        fn autocapitalization(&self) -> UITextAutocapitalizationType {
            match self.traits().purpose {
                TextPurpose::Prose => UITextAutocapitalizationType::Sentences,
                _ => UITextAutocapitalizationType::None,
            }
        }

        #[unsafe(method(autocorrectionType))]
        fn autocorrection(&self) -> UITextAutocorrectionType {
            match self.traits().purpose {
                TextPurpose::Prose => UITextAutocorrectionType::Default,
                _ => UITextAutocorrectionType::No,
            }
        }

        #[unsafe(method(spellCheckingType))]
        fn spell_checking(&self) -> UITextSpellCheckingType {
            match self.traits().purpose {
                TextPurpose::Prose => UITextSpellCheckingType::Default,
                _ => UITextSpellCheckingType::No,
            }
        }

        #[unsafe(method(keyboardType))]
        fn keyboard_type(&self) -> UIKeyboardType {
            match self.traits().purpose {
                TextPurpose::Email => UIKeyboardType::EmailAddress,
                TextPurpose::Phone => UIKeyboardType::PhonePad,
                TextPurpose::OneTimeCode => UIKeyboardType::NumberPad,
                TextPurpose::Url => UIKeyboardType::URL,
                TextPurpose::Username | TextPurpose::Password => UIKeyboardType::ASCIICapable,
                TextPurpose::Prose | TextPurpose::Plain => UIKeyboardType::Default,
            }
        }

        #[unsafe(method(returnKeyType))]
        fn return_key(&self) -> UIReturnKeyType {
            match (self.traits().multiline, self.traits().purpose) {
                (true, _) => UIReturnKeyType::Default,
                (false, TextPurpose::Plain | TextPurpose::Prose) => UIReturnKeyType::Done,
                (false, _) => UIReturnKeyType::Go,
            }
        }

        #[unsafe(method(isSecureTextEntry))]
        fn secure(&self) -> bool {
            self.traits().purpose == TextPurpose::Password
        }

        #[unsafe(method_id(textContentType))]
        fn content_type(&self) -> Option<Retained<UITextContentType>> {
            let kind = unsafe {
                match self.traits().purpose {
                    TextPurpose::Email => Some(UITextContentTypeEmailAddress),
                    TextPurpose::Phone => Some(UITextContentTypeTelephoneNumber),
                    TextPurpose::OneTimeCode => Some(UITextContentTypeOneTimeCode),
                    TextPurpose::Username => Some(UITextContentTypeUsername),
                    TextPurpose::Password => Some(UITextContentTypePassword),
                    TextPurpose::Prose | TextPurpose::Plain | TextPurpose::Url => None,
                }
            };
            kind.map(objc2::Message::retain)
        }
    }

    unsafe impl UIKeyInput for AquaTextView {
        #[unsafe(method(hasText))]
        fn has_text(&self) -> bool {
            self.ask(|client| client.document_len() > 0).unwrap_or(false)
        }

        #[unsafe(method(insertText:))]
        fn insert(&self, text: &NSString) {
            self.insert_text(&text.to_string(), None);
            callback_done();
        }

        #[unsafe(method(deleteBackward))]
        fn delete(&self) {
            match self.edit(|client| client.delete_backward()) {
                Some(Deletion::Key) => keyboard::tap(self.ivars().window, NamedKey::Backspace),
                Some(Deletion::Taken) | None => {}
            }
            callback_done();
        }
    }

    unsafe impl UITextInput for AquaTextView {
        #[unsafe(method_id(textInRange:))]
        fn text_in_range(&self, range: Option<&UITextRange>) -> Option<Retained<NSString>> {
            self.range_of(range)
                .and_then(|range| self.ask(|client| NSString::from_str(&client.text(range))))
        }

        #[unsafe(method(replaceRange:withText:))]
        fn replace(&self, range: Option<&UITextRange>, text: &NSString) {
            self.insert_text(&text.to_string(), self.range_of(range));
            callback_done();
        }

        #[unsafe(method_id(selectedTextRange))]
        fn selected_text_range(&self) -> Option<Retained<UITextRange>> {
            self.ask(|client| client.selected_range())
                .map(|range| self.range(range))
        }

        #[unsafe(method(setSelectedTextRange:))]
        fn set_selected_text_range(&self, range: Option<&UITextRange>) {
            if let Some(range) = self.range_of(range) {
                self.edit(|client| client.select(range));
                callback_done();
            }
        }

        #[unsafe(method_id(markedTextRange))]
        fn marked_text_range(&self) -> Option<Retained<UITextRange>> {
            self.ask(|client| client.marked_range())
                .flatten()
                .map(|range| self.range(range))
        }

        #[unsafe(method_id(markedTextStyle))]
        fn marked_text_style(
            &self,
        ) -> Option<Retained<NSDictionary<NSAttributedStringKey, AnyObject>>> {
            self.ivars().marked_style.borrow().clone()
        }

        #[unsafe(method(setMarkedTextStyle:))]
        fn set_marked_text_style(
            &self,
            style: Option<&NSDictionary<NSAttributedStringKey, AnyObject>>,
        ) {
            *self.ivars().marked_style.borrow_mut() = style.map(objc2::Message::retain);
        }

        #[unsafe(method(setMarkedText:selectedRange:))]
        fn set_marked_text(&self, text: Option<&NSString>, selected: NSRange) {
            let text = text.map_or_else(String::new, ToString::to_string);
            let clauses = match self.ivars().marked_style.borrow().as_deref() {
                Some(style) => marked::uniform(&text, style, unsafe { NSUnderlineStyleAttributeName }),
                None => Vec::new(),
            };
            self.mark(&text, clauses, selected);
        }

        #[unsafe(method(setAttributedMarkedText:selectedRange:))]
        fn set_attributed_marked_text(&self, text: Option<&NSAttributedString>, selected: NSRange) {
            let clauses = text.map_or_else(Vec::new, |text| {
                marked::clauses(text, unsafe { NSUnderlineStyleAttributeName }, None)
            });
            let text = text.map_or_else(String::new, |text| text.string().to_string());
            self.mark(&text, clauses, selected);
        }

        #[unsafe(method(unmarkText))]
        fn unmark(&self) {
            self.edit(|client| client.unmark_text());
            callback_done();
        }

        #[unsafe(method_id(beginningOfDocument))]
        fn beginning(&self) -> Retained<UITextPosition> {
            self.position(0)
        }

        #[unsafe(method_id(endOfDocument))]
        fn end(&self) -> Retained<UITextPosition> {
            self.position(self.length())
        }

        #[unsafe(method_id(textRangeFromPosition:toPosition:))]
        fn range_between(
            &self,
            from: Option<&UITextPosition>,
            to: Option<&UITextPosition>,
        ) -> Option<Retained<UITextRange>> {
            self.offset_of(from)
                .zip(self.offset_of(to))
                .map(|(from, to)| self.range(Utf16Range::between(from, to)))
        }

        #[unsafe(method_id(positionFromPosition:offset:))]
        fn position_by_offset(
            &self,
            from: Option<&UITextPosition>,
            offset: NSInteger,
        ) -> Option<Retained<UITextPosition>> {
            self.offset_of(from)
                .and_then(|from| from.checked_add_signed(offset))
                .filter(|offset| *offset <= self.length())
                .map(|offset| self.position(offset))
        }

        #[unsafe(method_id(positionFromPosition:inDirection:offset:))]
        fn position_in_direction(
            &self,
            from: Option<&UITextPosition>,
            direction: UITextLayoutDirection,
            offset: NSInteger,
        ) -> Option<Retained<UITextPosition>> {
            self.offset_of(from)
                .and_then(|at| self.step(at, direction, offset))
                .filter(|offset| *offset <= self.length())
                .map(|offset| self.position(offset))
        }

        #[unsafe(method_id(positionWithinRange:atCharacterOffset:))]
        fn character_position(
            &self,
            range: Option<&UITextRange>,
            offset: NSInteger,
        ) -> Option<Retained<UITextPosition>> {
            self.range_of(range).filter(|_| offset >= 0)
                .and_then(|range| self.navigation()?.position(range.start..range.end(), offset.cast_unsigned()))
                .map(|at| self.position(at))
        }

        #[unsafe(method(characterOffsetOfPosition:withinRange:))]
        fn character_offset(&self, position: Option<&UITextPosition>, range: Option<&UITextRange>) -> NSInteger {
            let offset = self.range_of(range).zip(self.offset_of(position)).and_then(|(range, at)| {
                self.navigation()?.offset(range.start..range.end(), at)
            });
            offset.map_or(NSInteger::MAX, usize::cast_signed)
        }

        #[unsafe(method(comparePosition:toPosition:))]
        fn compare(&self, a: Option<&UITextPosition>, b: Option<&UITextPosition>) -> NSComparisonResult {
            self.offset_of(a).cmp(&self.offset_of(b)).into()
        }

        #[unsafe(method(offsetFromPosition:toPosition:))]
        fn offset(&self, from: Option<&UITextPosition>, to: Option<&UITextPosition>) -> NSInteger {
            match (self.offset_of(from), self.offset_of(to)) {
                (Some(from), Some(to)) => to.cast_signed() - from.cast_signed(),
                (None, _) | (_, None) => 0,
            }
        }

        #[unsafe(method_id(inputDelegate))]
        fn input_delegate(&self) -> Option<Retained<Delegate>> {
            self.delegate()
        }

        #[unsafe(method(setInputDelegate:))]
        fn set_input_delegate(&self, delegate: Option<&Delegate>) {
            let weak = delegate.map(|delegate| {
                let object: &AnyObject = delegate.as_ref();
                Weak::new(object)
            });
            *self.ivars().delegate.borrow_mut() = weak;
        }

        #[unsafe(method_id(tokenizer))]
        fn tokenizer(&self) -> Retained<ProtocolObject<dyn UITextInputTokenizer>> {
            self.ivars()
                .tokenizer
                .borrow_mut()
                .get_or_insert_with(|| match self.access() {
                    Some(access) => unsafe {
                        Retained::from_raw(access.tokenizer(self.pointer()).as_ptr().cast())
                    }
                    .expect("invariant: the accessibility adapter makes a tokenizer"),
                    None => {
                        let mtm = MainThreadMarker::from(self);
                        ProtocolObject::from_retained(unsafe {
                            UITextInputStringTokenizer::initWithTextInput(
                                UITextInputStringTokenizer::alloc(mtm),
                                self,
                            )
                        })
                    }
                })
                .clone()
        }

        #[unsafe(method_id(positionWithinRange:farthestInDirection:))]
        fn farthest_position(
            &self,
            range: Option<&UITextRange>,
            direction: UITextLayoutDirection,
        ) -> Option<Retained<UITextPosition>> {
            self.range_of(range).and_then(|range| match direction {
                UITextLayoutDirection::Left | UITextLayoutDirection::Right => {
                    self.navigation()?.visual_edge(range.start..range.end(), direction == UITextLayoutDirection::Right)
                }
                UITextLayoutDirection::Up => Some(range.start),
                UITextLayoutDirection::Down => Some(range.end()),
                _ => None,
            }).map(|at| self.position(at))
        }

        #[unsafe(method_id(characterRangeByExtendingPosition:inDirection:))]
        fn extended_range(
            &self,
            position: Option<&UITextPosition>,
            direction: UITextLayoutDirection,
        ) -> Option<Retained<UITextRange>> {
            self.offset_of(position).and_then(|at| match direction {
                UITextLayoutDirection::Left | UITextLayoutDirection::Right => {
                    self.navigation()?.adjacent(at, direction == UITextLayoutDirection::Right)
                        .map(|range| Utf16Range::between(range.start, range.end))
                }
                _ => self.step(at, direction, 1).map(|to| Utf16Range::between(at, to)),
            }).map(|range| self.range(range))
        }

        #[unsafe(method(baseWritingDirectionForPosition:inDirection:))]
        fn writing_direction(
            &self,
            position: Option<&UITextPosition>,
            direction: UITextStorageDirection,
        ) -> NSWritingDirection {
            match self.offset_of(position).zip(self.navigation()) {
                Some((at, navigation)) => writing(navigation.direction(at, direction == UITextStorageDirection::Backward)),
                None => NSWritingDirection::Natural,
            }
        }

        #[unsafe(method(setBaseWritingDirection:forRange:))]
        fn set_writing_direction(&self, direction: NSWritingDirection, range: Option<&UITextRange>) {
            let direction = match direction {
                NSWritingDirection::LeftToRight => Some(Direction::LeftToRight),
                NSWritingDirection::RightToLeft => Some(Direction::RightToLeft),
                _ => None,
            };
            if let Some((range, navigation)) = self.range_of(range).zip(self.navigation()) {
                navigation.set_direction(&mut self.ivars().directions.borrow_mut(), range.start..range.end(), direction);
                self.conceal_native_caret();
            }
        }

        #[unsafe(method(firstRectForRange:))]
        fn first_rect(&self, range: Option<&UITextRange>) -> CGRect {
            let first = self.range_of(range).and_then(|range| {
                self.ask(|client| {
                    client
                        .line_rects(range)
                        .first()
                        .copied()
                        .or_else(|| client.caret_rect(range.start))
                })
            });
            self.local(first.flatten().unwrap_or_default())
        }

        #[unsafe(method(caretRectForPosition:))]
        fn caret_rect(&self, position: Option<&UITextPosition>) -> CGRect {
            let caret = self.offset_of(position)
                .and_then(|offset| self.ask(|client| client.caret_rect(offset)));
            self.local(caret.flatten().unwrap_or_default())
        }

        #[unsafe(method_id(selectionRectsForRange:))]
        fn selection_rects(&self, range: Option<&UITextRange>) -> Retained<NSArray<UITextSelectionRect>> {
            let rects = self.range_of(range).zip(self.navigation())
                .and_then(|(range, navigation)| self.ask(|client| {
                    client.line_rects(range).into_iter().map(|rect| {
                        let at = client.closest_offset((rect.x, rect.y + rect.height / 2.0));
                        (self.local(rect), writing(navigation.direction(at, false)))
                    }).collect()
                }))
                .unwrap_or_else(Vec::new);
            NSArray::from_retained_slice(&selection_rects(MainThreadMarker::from(self), rects))
        }

        #[unsafe(method_id(closestPositionToPoint:))]
        fn closest(&self, point: CGPoint) -> Option<Retained<UITextPosition>> {
            let at = self.in_window(point);
            self.ask(|client| client.closest_offset(at))
                .map(|offset| self.position(offset))
        }

        #[unsafe(method_id(closestPositionToPoint:withinRange:))]
        fn closest_within(
            &self,
            point: CGPoint,
            range: Option<&UITextRange>,
        ) -> Option<Retained<UITextPosition>> {
            let at = self.in_window(point);
            self.range_of(range)
                .zip(self.ask(|client| client.closest_offset(at)))
                .map(|(range, offset)| self.position(offset.clamp(range.start, range.end())))
        }

        #[unsafe(method_id(characterRangeAtPoint:))]
        fn character_range(&self, point: CGPoint) -> Option<Retained<UITextRange>> {
            let at = self.in_window(point);
            self.ask(|client| client.closest_offset(at))
                .and_then(|offset| self.navigation()?.character(offset))
                .map(|range| self.range(Utf16Range::between(range.start, range.end)))
        }
    }

    unsafe impl UITextInteractionDelegate for AquaTextView {
        #[unsafe(method(interactionShouldBegin:atPoint:))]
        fn interaction_should_begin(&self, _interaction: &UITextInteraction, at: CGPoint) -> bool {
            let caret = self.ask(|client| client.selected_range());
            let editing = self.isFirstResponder()
                && caret.is_some_and(|selected| reaches(self.bounds(), at, selected));
            self.ivars().touched.set(caret.filter(|_| editing).map(|selected| Touched {
                at,
                selected,
                since: std::time::Instant::now(),
            }));
            editing
        }

        #[unsafe(method(interactionDidEnd:))]
        fn interaction_did_end(&self, _interaction: &UITextInteraction) {
            self.offer_caret_menu();
            callback_done();
        }
    }
);

impl crate::Window {
    pub fn reset_text_context(self) {
        if let Some(view) = crate::state::window(self.id(), |window| window.text_view.clone()) {
            *view.ivars().marked_style.borrow_mut() = None;
            *view.ivars().directions.borrow_mut() = Directions::default();
        }
    }
}

impl AquaTextView {
    pub(crate) fn new(mtm: MainThreadMarker, window: WindowId) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Ivars {
            window,
            delegate: RefCell::new(None),
            tokenizer: RefCell::new(None),
            editing: Cell::new(false),
            marked_style: RefCell::new(None),
            directions: RefCell::new(Directions::default()),
            touched: Cell::new(None),
        });
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: CGRect::ZERO] };
        let interaction =
            UITextInteraction::textInteractionForMode(UITextInteractionMode::Editable, mtm);
        unsafe { interaction.setTextInput(Some(&this)) };
        interaction.setDelegate(Some(ProtocolObject::from_ref(&*this)));
        let interaction: &ProtocolObject<dyn UIInteraction> =
            ProtocolObject::from_ref(&*interaction);
        this.addInteraction(interaction);
        this
    }

    fn offer_caret_menu(&self) {
        let Some(touched) = self.ivars().touched.take() else {
            return;
        };
        let Some((selected, filled)) =
            self.ask(|client| (client.selected_range(), client.document_len() > 0))
        else {
            return;
        };
        let stayed = selected == touched.selected || touched.since.elapsed() >= HOLD;
        if selected.len > 0 || !stayed {
            return;
        }
        let (x, y) = self.in_window(touched.at);
        let menu = EditMenu::Field {
            selected: false,
            filled,
            secret: self.traits().purpose == TextPurpose::Password,
        };
        if let Some(view) = crate::state::window(self.ivars().window, |window| window.view.clone())
        {
            view.show_edit_menu(Point::new(x as f32, y as f32), menu);
        }
    }

    fn client(&self) -> Option<crate::state::SharedClient> {
        crate::state::window(self.ivars().window, |window| window.text_client.clone()).flatten()
    }

    fn ask<T>(&self, question: impl FnOnce(&dyn TextInputClient) -> T) -> Option<T> {
        self.client().map(|client| question(&**client.borrow()))
    }

    fn edit<T>(&self, change: impl FnOnce(&mut dyn TextInputClient) -> T) -> Option<T> {
        let client = self.client()?;
        self.ivars().editing.set(true);
        let result = change(&mut **client.borrow_mut());
        self.ivars().editing.set(false);
        Some(result)
    }

    fn mark(&self, text: &str, clauses: Vec<PreeditClause>, selected: NSRange) {
        self.edit(|client| {
            client.set_marked_text(
                text,
                clauses,
                Utf16Range {
                    start: selected.location,
                    len: selected.length,
                },
            )
        });
        callback_done();
    }

    fn traits(&self) -> ImeTraits {
        self.ask(|client| client.traits()).unwrap_or_default()
    }

    fn length(&self) -> usize {
        self.ask(|client| client.document_len()).unwrap_or(0)
    }

    fn access(&self) -> Option<SharedAccess> {
        crate::state::window(self.ivars().window, |window| window.access.clone()).flatten()
    }

    fn navigation(&self) -> Option<Navigation> {
        self.ask(|client| {
            let text = client.text(Utf16Range {
                start: 0,
                len: client.document_len(),
            });
            Navigation::new(&text, &self.ivars().directions.borrow())
        })
    }

    fn step(
        &self,
        at: usize,
        direction: UITextLayoutDirection,
        offset: NSInteger,
    ) -> Option<usize> {
        match direction {
            UITextLayoutDirection::Left => self.navigation()?.step(at, offset.checked_neg()?),
            UITextLayoutDirection::Right => self.navigation()?.step(at, offset),
            UITextLayoutDirection::Up => {
                let lines = offset.checked_neg()?;
                self.ask(|client| client.offset_on_next_line(at, lines))
            }
            UITextLayoutDirection::Down => {
                self.ask(|client| client.offset_on_next_line(at, offset))
            }
            _ => None,
        }
    }

    fn position(&self, offset: usize) -> Retained<UITextPosition> {
        match self.access() {
            Some(access) => {
                unsafe { Retained::from_raw(access.text_position(offset).as_ptr().cast()) }
                    .expect("invariant: the accessibility adapter makes a text position")
            }
            None => AquaTextPosition::new(MainThreadMarker::from(self), offset),
        }
    }

    fn range(&self, range: Utf16Range) -> Retained<UITextRange> {
        match self.access() {
            Some(access) => unsafe {
                Retained::from_raw(access.text_range(range.start, range.end()).as_ptr().cast())
            }
            .expect("invariant: the accessibility adapter makes a text range"),
            None => AquaTextRange::new(MainThreadMarker::from(self), range),
        }
    }

    fn offset_of(&self, position: Option<&UITextPosition>) -> Option<usize> {
        let position = position?;
        let offset = offset_of(position).or_else(|| {
            self.access()
                .and_then(|access| unsafe { access.text_offset(NonNull::from(position).cast()) })
        });
        Some(offset.expect("invariant: UIKit hands back only the positions this view made"))
    }

    fn range_of(&self, range: Option<&UITextRange>) -> Option<Utf16Range> {
        let range = range?;
        let span = range_of(range).or_else(|| {
            self.access()
                .and_then(|access| unsafe { access.text_span(NonNull::from(range).cast()) })
                .map(|(start, end)| Utf16Range::between(start, end))
        });
        Some(span.expect("invariant: UIKit hands back only the ranges this view made"))
    }

    fn pointer(&self) -> NonNull<c_void> {
        NonNull::from(self).cast()
    }

    fn local(&self, rect: ViewRect) -> CGRect {
        let origin = self.frame().origin;
        CGRect::new(
            CGPoint::new(rect.x - origin.x, rect.y - origin.y),
            CGSize::new(rect.width, rect.height),
        )
    }

    fn in_window(&self, point: CGPoint) -> (f64, f64) {
        let origin = self.frame().origin;
        (point.x + origin.x, point.y + origin.y)
    }

    fn insert_text(&self, text: &str, replacement: Option<Utf16Range>) {
        let window = self.ivars().window;
        let composing = self.ask(|client| client.marked_range()).flatten().is_some();
        if text == "\n" && replacement.is_none() && !composing && !self.traits().multiline {
            keyboard::tap(window, NamedKey::Enter);
            return;
        }
        match self.edit(|client| client.insert_text(text, replacement)) {
            Some(Insertion::Typed) => emit(
                window,
                ShellEvent::Input(InputEvent::TextInput { text: text.into() }),
            ),
            Some(Insertion::Taken) | None => {}
        }
    }

    pub(crate) fn select_everything(&self) {
        let everything = Utf16Range {
            start: 0,
            len: self.length(),
        };
        self.select_in_document(everything);
    }

    fn select_in_document(&self, range: Utf16Range) {
        self.tell_delegate(|delegate, input| delegate.selectionWillChange(Some(input)));
        self.edit(|client| client.select(range));
        self.tell_delegate(|delegate, input| delegate.selectionDidChange(Some(input)));
        self.conceal_native_caret();
        callback_done();
    }

    fn command(&self, letter: char) {
        keyboard::shortcut(self.ivars().window, letter);
        callback_done();
    }

    fn delegate(&self) -> Option<Retained<Delegate>> {
        let object = self.ivars().delegate.borrow().as_ref()?.load()?;
        Some(unsafe { Retained::cast_unchecked(object) })
    }

    pub(crate) fn tell_delegate(
        &self,
        tell: impl FnOnce(&Delegate, &ProtocolObject<dyn UITextInput>),
    ) {
        if self.ivars().editing.get() {
            return;
        }
        if let Some(delegate) = self.delegate() {
            tell(&delegate, ProtocolObject::from_ref(self));
            self.conceal_native_caret();
        }
    }

    pub(crate) fn place(&self) {
        let Some(area) = self.ask(|client| client.area()) else {
            return;
        };
        let frame = CGRect::new(
            CGPoint::new(area.x, area.y),
            CGSize::new(area.width, area.height),
        );
        if self.frame() != frame {
            self.setFrame(frame);
        }
        self.conceal_native_caret();
    }

    pub(crate) fn begin(&self) {
        self.place();
        self.becomeFirstResponder();
        self.conceal_native_caret();
        if let Some(access) = self.access() {
            unsafe { access.editing(Some(self.pointer())) };
        }
    }

    pub(crate) fn finish(&self) {
        if let Some(access) = self.access() {
            unsafe { access.editing(None) };
        }
    }

    fn conceal_native_caret(&self) {
        self.interactions()
            .iter()
            .filter_map(|interaction| {
                AnyObject::downcast_ref::<UITextSelectionDisplayInteraction>(interaction.as_ref())
                    .map(objc2::Message::retain)
            })
            .for_each(|display| {
                let mtm = MainThreadMarker::from(self);
                if !display.cursorView().isKindOfClass(HiddenCaret::class()) {
                    unsafe { display.setCursorView(&HiddenCaret::new(mtm)) };
                }
                if !display
                    .highlightView()
                    .isKindOfClass(HiddenHighlight::class())
                {
                    unsafe { display.setHighlightView(&HiddenHighlight::new(mtm)) };
                }
                display.setNeedsSelectionUpdate();
            });
    }
}
