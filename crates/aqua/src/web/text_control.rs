use aqua_protocol::Utf16Range;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Element, HtmlInputElement, HtmlTextAreaElement};

use super::ime::FieldState;

#[derive(Clone, PartialEq)]
pub(super) enum TextControl {
    Line(HtmlInputElement),
    Area(HtmlTextAreaElement),
}

impl TextControl {
    pub(super) fn of(element: &Element) -> Option<Self> {
        if let Some(area) = element.dyn_ref::<HtmlTextAreaElement>() {
            return Some(Self::Area(area.clone()));
        }
        element
            .dyn_ref::<HtmlInputElement>()
            .filter(|input| matches!(input.type_().as_str(), "text" | "password"))
            .map(|input| Self::Line(input.clone()))
    }

    pub(super) fn element(&self) -> &Element {
        match self {
            Self::Line(input) => input,
            Self::Area(area) => area,
        }
    }

    pub(super) fn value(&self) -> String {
        match self {
            Self::Line(input) => input.value(),
            Self::Area(area) => area.value(),
        }
    }

    pub(super) fn set_value(&self, value: &str) {
        match self {
            Self::Line(input) => input.set_value(value),
            Self::Area(area) => area.set_value(value),
        }
    }

    pub(super) fn field(&self) -> Result<FieldState, JsValue> {
        let (start, end, direction) = match self {
            Self::Line(input) => (
                input.selection_start()?,
                input.selection_end()?,
                input.selection_direction()?,
            ),
            Self::Area(area) => (
                area.selection_start()?,
                area.selection_end()?,
                area.selection_direction()?,
            ),
        };
        let start = start.expect("invariant: text controls report a selection");
        let end = end.expect("invariant: text controls report a selection");
        Ok(FieldState {
            value: self.value(),
            selection: Utf16Range::new(start, end),
            reversed: direction.as_deref() == Some("backward") && start != end,
        })
    }

    pub(super) fn show(&self, desired: &FieldState) -> Result<(), JsValue> {
        let current = self.field()?;
        if current == *desired {
            return Ok(());
        }
        if current.value != desired.value {
            self.set_value(&desired.value);
        }
        let Utf16Range { start, end } = desired.selection;
        let direction = if desired.reversed { "backward" } else { "none" };
        match self {
            Self::Line(input) => input.set_selection_range_with_direction(start, end, direction),
            Self::Area(area) => area.set_selection_range_with_direction(start, end, direction),
        }
    }
}
