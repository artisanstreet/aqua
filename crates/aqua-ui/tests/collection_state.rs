use std::rc::Rc;

use aqua_ui::collection::{
    CollectionDescriptor, CollectionError, CollectionLayout, CollectionRevealAlignment,
    CollectionRole, CollectionSource,
};
use aqua_ui::collection_runtime::CollectionState;
use aqua_ui::element::{ui, Element, Key};
use aqua_ui::style::Style;

struct Rows(Vec<u64>);

impl CollectionSource for Rows {
    fn len(&self) -> usize {
        self.0.len()
    }
    fn key(&self, index: usize) -> Key {
        Key::U64(self.0[index])
    }
    fn layout(&self, width: f32) -> CollectionLayout {
        CollectionLayout {
            content_width: width,
            column_widths: Vec::new(),
        }
    }
    fn row(&self, _: usize, _: &CollectionLayout) -> Element {
        ui::Container::builder().build()
    }
    fn header(&self, _: &CollectionLayout) -> Option<Element> {
        None
    }
    fn role(&self) -> CollectionRole {
        CollectionRole::List
    }
    fn validate(&self) -> Result<(), CollectionError> {
        Ok(())
    }
}

fn gapped(rows: impl IntoIterator<Item = u64>, overscan: usize) -> CollectionDescriptor {
    CollectionDescriptor::new(
        Rc::new(Rows(rows.into_iter().collect())),
        vec![Style::new().column().gap(4.0)],
        true,
        32.0,
        overscan,
    )
}

fn state(rows: impl IntoIterator<Item = u64>) -> CollectionState {
    let mut state = CollectionState::new(gapped(rows, 4)).unwrap();
    state.set_viewport(800.0, 600.0);
    state
}

fn top(state: &CollectionState, row: usize) -> f32 {
    state
        .reveal_target_at(row, CollectionRevealAlignment::Start, 0.0)
        .unwrap()
}

#[test]
fn a_measured_row_occupies_its_height_margins_and_gap() {
    let mut state = state(0..100);
    assert_eq!(top(&state, 10), 360.0);
    assert!(state.note_measured(0, 32.0, 2.0, 3.0));
    assert_eq!(top(&state, 1), 41.0);
    assert!(!state.note_measured(0, 32.0, 2.0, 3.0));
    assert!(state.note_measured(3, 0.0, 0.0, 0.0));
    assert!(state.note_measured(4, 32.25, 0.0, 0.0));
    assert!(state.note_measured(5, 32.0, -4.0, 0.0));
    assert_eq!(top(&state, 6), 41.0 + 36.0 + 36.0 + 4.0 + 36.25 + 32.0);
}

#[test]
fn heights_that_cannot_be_laid_out_leave_the_geometry_alone() {
    let mut state = state(0..100);
    for (row, height, margin) in [
        (6, f32::NAN, 0.0),
        (6, f32::INFINITY, 0.0),
        (6, -1.0, 0.0),
        (6, 1.0, -14.0),
        (999, 10.0, 0.0),
    ] {
        assert!(!state.note_measured(row, height, margin, 0.0));
    }
    assert_eq!(top(&state, 20), 720.0);
}

#[test]
fn a_row_above_the_reader_shifts_the_scroll_offset_by_its_growth() {
    let mut state = state(0..100);
    state.set_scroll(0.0, 365.0);
    assert!(state.note_measured(0, 40.0, 0.0, 0.0));
    assert_eq!(state.scroll().1, 373.0);
    assert!(state.note_measured(20, 90.0, 0.0, 0.0));
    assert_eq!(state.scroll().1, 373.0);
}

#[test]
fn a_measured_height_moves_with_its_row() {
    let mut state = state(0..100);
    assert!(state.note_measured(7, 50.0, 1.0, 1.0));
    state.refresh(gapped((0..100).rev(), 4)).unwrap();
    assert_eq!(top(&state, 8), 288.0);
    state.refresh(gapped((0..30).rev(), 4)).unwrap();
    assert_eq!(top(&state, 7), 252.0);
    state.refresh(gapped(5..100, 4)).unwrap();
    assert_eq!(top(&state, 3) - top(&state, 2), 56.0);
}

#[test]
fn a_window_stays_inside_the_list_for_any_overscan_and_scroll() {
    for (overscan, scroll) in [
        (usize::MAX, 0.0),
        (usize::MAX, 3_000.0),
        (0, f32::NAN),
        (3, f32::INFINITY),
        (3, -500.0),
        (3, 1.0e12),
    ] {
        let mut state = CollectionState::new(gapped(0..100, overscan)).unwrap();
        state.set_viewport(800.0, 600.0);
        state.set_scroll(0.0, scroll);
        let window = state.desired_window();
        assert!(window.start < window.end && window.end <= 100, "{window:?}");
        assert!(state.scroll().1 >= 0.0 && state.scroll().1 <= 2_996.0);
    }
}
