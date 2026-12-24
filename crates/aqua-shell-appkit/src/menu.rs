use crate::view::AquaView;
use aqua_core::{InputEvent, Key, KeyEvent, Modifiers};
use aqua_shell::ShellEvent;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, Sel};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadOnly};
use objc2_app_kit::{NSApplication, NSEventModifierFlags, NSMenu, NSMenuItem};
use objc2_foundation::{MainThreadMarker, NSObject, NSProcessInfo, NSString};
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standard {
    About,
    Hide,
    HideOthers,
    ShowAll,
    Quit,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
    Minimize,
    Zoom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shortcut {
    key: char,
    modifiers: Modifiers,
}

impl Shortcut {
    pub fn command(key: char) -> Self {
        Self {
            key: key.to_ascii_lowercase(),
            modifiers: Modifiers::LOGO,
        }
    }

    #[must_use]
    pub fn with(self, modifiers: Modifiers) -> Self {
        Self {
            modifiers: self.modifiers.union(modifiers),
            ..self
        }
    }

    fn matches(self, key: KeyEvent) -> bool {
        let typed = match key.key {
            Key::Char(typed) => typed.to_ascii_lowercase(),
            Key::Named(_) => return false,
        };
        typed == self.key && key.modifiers == self.modifiers
    }
}

#[derive(Clone)]
pub enum Item {
    Separator,
    Standard(Standard),
    Action {
        title: String,
        shortcut: Option<Shortcut>,
        run: Rc<dyn Fn()>,
    },
    Submenu(Menu),
}

impl Item {
    pub fn action(
        title: impl Into<String>,
        shortcut: Option<Shortcut>,
        run: impl Fn() + 'static,
    ) -> Self {
        Self::Action {
            title: title.into(),
            shortcut,
            run: Rc::new(run),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Plain,
    Windows,
}

#[derive(Clone)]
pub struct Menu {
    title: String,
    items: Vec<Item>,
    role: Role,
}

impl Menu {
    pub fn new(title: impl Into<String>, items: impl IntoIterator<Item = Item>) -> Self {
        Self {
            title: title.into(),
            items: items.into_iter().collect(),
            role: Role::Plain,
        }
    }

    pub fn application() -> Self {
        Self::new(
            app_name(),
            [
                Item::Standard(Standard::About),
                Item::Separator,
                Item::Standard(Standard::Hide),
                Item::Standard(Standard::HideOthers),
                Item::Standard(Standard::ShowAll),
                Item::Separator,
                Item::Standard(Standard::Quit),
            ],
        )
    }

    pub fn edit() -> Self {
        Self::new(
            "Edit",
            [
                Item::Standard(Standard::Undo),
                Item::Standard(Standard::Redo),
                Item::Separator,
                Item::Standard(Standard::Cut),
                Item::Standard(Standard::Copy),
                Item::Standard(Standard::Paste),
                Item::Standard(Standard::SelectAll),
            ],
        )
    }

    pub fn window() -> Self {
        Self {
            role: Role::Windows,
            ..Self::new(
                "Window",
                [
                    Item::Standard(Standard::Minimize),
                    Item::Standard(Standard::Zoom),
                ],
            )
        }
    }
}

#[derive(Clone)]
pub struct MenuBar(Vec<Menu>);

impl MenuBar {
    pub fn new(menus: impl IntoIterator<Item = Menu>) -> Self {
        Self(menus.into_iter().collect())
    }
}

impl Default for MenuBar {
    fn default() -> Self {
        Self::new([Menu::application(), Menu::edit(), Menu::window()])
    }
}

enum Installed {
    Waiting(MenuBar),
    Live(MenuBar),
}

thread_local! {
    static BAR: RefCell<Option<Installed>> = const { RefCell::new(None) };
}

struct ActionIvars {
    run: Rc<dyn Fn()>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AquaMenuAction"]
    #[ivars = ActionIvars]
    struct MenuAction;

    impl MenuAction {
        #[unsafe(method(run:))]
        fn run(&self, _sender: Option<&AnyObject>) {
            (self.ivars().run)();
            crate::looping::callback_done();
        }
    }

    unsafe impl NSObjectProtocol for MenuAction {}
);

impl MenuAction {
    fn new(mtm: MainThreadMarker, run: Rc<dyn Fn()>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ActionIvars { run });
        unsafe { msg_send![super(this), init] }
    }
}

fn app_name() -> String {
    NSProcessInfo::processInfo().processName().to_string()
}

fn flags(modifiers: Modifiers) -> NSEventModifierFlags {
    [
        (Modifiers::SHIFT, NSEventModifierFlags::Shift),
        (Modifiers::CONTROL, NSEventModifierFlags::Control),
        (Modifiers::ALT, NSEventModifierFlags::Option),
        (Modifiers::LOGO, NSEventModifierFlags::Command),
    ]
    .into_iter()
    .filter(|(modifier, _)| modifiers.contains(*modifier))
    .fold(NSEventModifierFlags::empty(), |all, (_, flag)| all | flag)
}

fn standard(which: Standard) -> (String, Sel, Option<Shortcut>) {
    let titled = |title: &str, action, shortcut| (title.to_owned(), action, shortcut);
    let named = |verb: &str| format!("{verb} {}", app_name());
    let command = |key| Some(Shortcut::command(key));
    match which {
        Standard::About => (named("About"), sel!(orderFrontStandardAboutPanel:), None),
        Standard::Hide => (named("Hide"), sel!(hide:), command('h')),
        Standard::HideOthers => titled(
            "Hide Others",
            sel!(hideOtherApplications:),
            Some(Shortcut::command('h').with(Modifiers::ALT)),
        ),
        Standard::ShowAll => titled("Show All", sel!(unhideAllApplications:), None),
        Standard::Quit => (named("Quit"), sel!(terminate:), command('q')),
        Standard::Undo => titled("Undo", sel!(undo:), command('z')),
        Standard::Redo => titled(
            "Redo",
            sel!(redo:),
            Some(Shortcut::command('z').with(Modifiers::SHIFT)),
        ),
        Standard::Cut => titled("Cut", sel!(cut:), command('x')),
        Standard::Copy => titled("Copy", sel!(copy:), command('c')),
        Standard::Paste => titled("Paste", sel!(paste:), command('v')),
        Standard::SelectAll => titled("Select All", sel!(selectAll:), command('a')),
        Standard::Minimize => titled("Minimize", sel!(performMiniaturize:), command('m')),
        Standard::Zoom => titled("Zoom", sel!(performZoom:), None),
    }
}

fn native_item(
    mtm: MainThreadMarker,
    title: &str,
    action: Sel,
    shortcut: Option<Shortcut>,
) -> Retained<NSMenuItem> {
    let key = shortcut.map_or_else(String::new, |shortcut| shortcut.key.to_string());
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            Some(action),
            &NSString::from_str(&key),
        )
    };
    if let Some(shortcut) = shortcut {
        item.setKeyEquivalentModifierMask(flags(shortcut.modifiers));
    }
    item
}

fn build_item(mtm: MainThreadMarker, item: &Item) -> Retained<NSMenuItem> {
    match item {
        Item::Separator => NSMenuItem::separatorItem(mtm),
        Item::Standard(which) => {
            let (title, action, shortcut) = standard(*which);
            native_item(mtm, &title, action, shortcut)
        }
        Item::Action {
            title,
            shortcut,
            run,
        } => {
            let target = MenuAction::new(mtm, run.clone());
            let native = native_item(mtm, title, sel!(run:), *shortcut);
            unsafe {
                native.setTarget(Some(&target));
                native.setRepresentedObject(Some(&target));
            }
            native
        }
        Item::Submenu(menu) => {
            let holder = NSMenuItem::new(mtm);
            holder.setTitle(&NSString::from_str(&menu.title));
            holder.setSubmenu(Some(&build_menu(mtm, menu)));
            holder
        }
    }
}

fn build_menu(mtm: MainThreadMarker, menu: &Menu) -> Retained<NSMenu> {
    let native = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(&menu.title));
    for item in &menu.items {
        native.addItem(&build_item(mtm, item));
    }
    native
}

fn install(mtm: MainThreadMarker, app: &NSApplication, bar: &MenuBar) {
    let native = NSMenu::new(mtm);
    app.setWindowsMenu(None);
    for menu in &bar.0 {
        let built = build_menu(mtm, menu);
        let holder = NSMenuItem::new(mtm);
        holder.setSubmenu(Some(&built));
        native.addItem(&holder);
        if menu.role == Role::Windows {
            app.setWindowsMenu(Some(&built));
        }
    }
    app.setMainMenu(Some(&native));
}

pub fn set_menu_bar(bar: MenuBar) {
    let mtm = MainThreadMarker::new().expect("invariant: the menu bar is set on the main thread");
    let live = BAR.with_borrow(|current| matches!(current, Some(Installed::Live(_))));
    if live {
        install(mtm, &crate::app::shared(mtm), &bar);
    }
    BAR.set(Some(match live {
        true => Installed::Live(bar),
        false => Installed::Waiting(bar),
    }));
}

pub(crate) fn launched(mtm: MainThreadMarker, app: &NSApplication) {
    let bar = match BAR.take() {
        Some(Installed::Waiting(bar) | Installed::Live(bar)) => bar,
        None => MenuBar::default(),
    };
    install(mtm, app, &bar);
    BAR.set(Some(Installed::Live(bar)));
}

fn claimed(items: &[Item], key: KeyEvent) -> bool {
    items.iter().any(|item| match item {
        Item::Action {
            shortcut: Some(shortcut),
            ..
        } => shortcut.matches(key),
        Item::Submenu(menu) => claimed(&menu.items, key),
        Item::Action { shortcut: None, .. } | Item::Separator | Item::Standard(_) => false,
    })
}

pub(crate) fn claims(key: KeyEvent) -> bool {
    BAR.with_borrow(|current| match current {
        Some(Installed::Live(bar)) => bar.0.iter().any(|menu| claimed(&menu.items, key)),
        Some(Installed::Waiting(_)) | None => false,
    })
}

pub(crate) fn edit(view: &AquaView, which: Standard) {
    let (_, _, shortcut) = standard(which);
    let shortcut = shortcut.expect("invariant: every edit command has a shortcut");
    let key = KeyEvent {
        key: Key::Char(shortcut.key),
        modifiers: shortcut.modifiers,
        repeat: false,
    };
    for input in [InputEvent::KeyDown(key), InputEvent::KeyUp(key)] {
        crate::looping::emit(view.id(), ShellEvent::Input(input));
    }
    crate::looping::callback_done();
}
