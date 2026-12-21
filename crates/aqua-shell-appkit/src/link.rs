use crate::looping::emit;
use aqua_protocol::WindowId;
use aqua_shell::ShellEvent;
use std::cell::RefCell;

thread_local! {
    static WAITING: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn target() -> Option<WindowId> {
    crate::window::Window::engaged()
        .map(crate::window::Window::id)
        .or_else(|| crate::state::window_ids().first().copied())
}

pub(crate) fn opened(links: impl IntoIterator<Item = String>) {
    match target() {
        Some(id) => links
            .into_iter()
            .for_each(|link| emit(id, ShellEvent::OpenUrl(link))),
        None => WAITING.with_borrow_mut(|waiting| waiting.extend(links)),
    }
    crate::looping::callback_done();
}

pub(crate) fn window_created(id: WindowId) {
    for link in WAITING.take() {
        emit(id, ShellEvent::OpenUrl(link));
    }
}
