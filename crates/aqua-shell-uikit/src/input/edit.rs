use aqua_core::Modifiers;
use objc2::rc::Retained;
use objc2::runtime::Sel;
use objc2::sel;
use objc2_foundation::{MainThreadMarker, NSArray, NSString};
use objc2_ui_kit::{UIKeyCommand, UIKeyModifierFlags};

use crate::model::edit::Action;

fn actions() -> [(Action, Sel, &'static str); 6] {
    [
        (Action::Undo, sel!(undo:), "Undo"),
        (Action::Redo, sel!(redo:), "Redo"),
        (Action::Cut, sel!(cut:), "Cut"),
        (Action::Copy, sel!(copy:), "Copy"),
        (Action::Paste, sel!(paste:), "Paste"),
        (Action::SelectAll, sel!(selectAll:), "Select All"),
    ]
}

pub(crate) fn action(selector: Sel) -> Option<Action> {
    actions()
        .into_iter()
        .find_map(|(action, sel, _)| (sel == selector).then_some(action))
}

pub(crate) fn commands(mtm: MainThreadMarker) -> Retained<NSArray<UIKeyCommand>> {
    let commands = actions().map(|(action, selector, title)| {
        let (letter, modifiers) = action.chord();
        let mut flags = UIKeyModifierFlags::Command;
        if modifiers.contains(Modifiers::SHIFT) {
            flags |= UIKeyModifierFlags::Shift;
        }
        let command = unsafe {
            UIKeyCommand::keyCommandWithInput_modifierFlags_action(
                &NSString::from_str(&letter.to_string()),
                flags,
                selector,
                mtm,
            )
        };
        command.setTitle(&NSString::from_str(title));
        command
    });
    NSArray::from_retained_slice(&commands)
}
