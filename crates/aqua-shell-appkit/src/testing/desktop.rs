use std::path::Path;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::Message;
use objc2_app_kit::NSApplicationDelegate;
use objc2_app_kit::{
    NSAppearance, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSMenu, NSModalResponseOK,
    NSRunningApplication, NSWindow, NSWindowWillBeginSheetNotification, NSWorkspace,
};
use objc2_foundation::NSArray;
use objc2_foundation::{
    MainThreadMarker, NSBundle, NSDistributedNotificationCenter, NSNotification,
    NSNotificationCenter, NSObjectProtocol, NSString, NSURL,
};

pub fn request_termination() -> Arc<AtomicBool> {
    let answered = Arc::new(AtomicBool::new(false));
    let flag = answered.clone();
    DispatchQueue::main().exec_async(move || {
        crate::app::shared(main_thread()).terminate(None);
        flag.store(true, Ordering::Release);
    });
    answered
}

fn main_thread() -> MainThreadMarker {
    MainThreadMarker::new().expect("tests drive AppKit from the main thread")
}

pub fn set_app_appearance(dark: Option<bool>) {
    let name = dark.map(|dark| match dark {
        true => unsafe { NSAppearanceNameDarkAqua },
        false => unsafe { NSAppearanceNameAqua },
    });
    let appearance = name.and_then(NSAppearance::appearanceNamed);
    crate::app::shared(main_thread()).setAppearance(appearance.as_deref());
}

pub fn post_distributed(name: &str) {
    unsafe {
        NSDistributedNotificationCenter::defaultCenter()
            .postNotificationName_object_userInfo_deliverImmediately(
                &NSString::from_str(name),
                None,
                None,
                true,
            );
    }
}

pub fn default_application_for(path: &Path) -> Option<String> {
    let url = NSURL::from_file_path(path)?;
    let app = NSWorkspace::sharedWorkspace().URLForApplicationToOpenURL(&url)?;
    NSBundle::bundleWithURL(&app)?
        .bundleIdentifier()
        .map(|identifier| identifier.to_string())
}

fn running_with(bundle: &str) -> Vec<Retained<NSRunningApplication>> {
    NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(bundle))
        .to_vec()
}

pub fn running(bundle: &str) -> bool {
    running_with(bundle).iter().any(|app| !app.isTerminated())
}

pub fn terminate(bundle: &str) {
    for app in running_with(bundle) {
        app.forceTerminate();
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnsweredSheet {
    pub parent_title: String,
    pub sheet_class: Option<String>,
}

pub struct SheetAnswer {
    _observer: Retained<ProtocolObject<dyn NSObjectProtocol>>,
}

struct Parent(Retained<NSWindow>);

unsafe impl Send for Parent {}

fn accept(parent: &NSWindow) {
    let sheet = parent.attachedSheet();
    let answered = AnsweredSheet {
        parent_title: parent.title().to_string(),
        sheet_class: sheet
            .as_ref()
            .map(|sheet| sheet.class().name().to_string_lossy().into_owned()),
    };
    println!("sheet {answered:?}");
    if let Some(sheet) = sheet {
        parent.endSheet_returnCode(&sheet, NSModalResponseOK);
    }
}

pub fn accept_next_sheet() -> SheetAnswer {
    let _mtm = main_thread();
    let block = RcBlock::new(move |notification: NonNull<NSNotification>| {
        let notification = unsafe { notification.as_ref() };
        let parent = notification
            .object()
            .and_then(|object| object.downcast::<NSWindow>().ok())
            .expect("NSWindowWillBeginSheetNotification names its parent window");
        let parent = Parent(parent);
        DispatchQueue::main().exec_async(move || {
            let parent = parent;
            accept(&parent.0);
        });
    });
    let observer = unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
            Some(NSWindowWillBeginSheetNotification),
            None,
            None,
            &block,
        )
    };
    SheetAnswer {
        _observer: observer,
    }
}

pub const PRESSURE_NOTE_FLOOR: u64 = 10 * 1024 * 1024;

pub fn footprint_bytes() -> u64 {
    let mut info = std::mem::MaybeUninit::<libc::rusage_info_v2>::zeroed();
    let status = unsafe {
        libc::proc_pid_rusage(
            std::process::id() as libc::c_int,
            libc::RUSAGE_INFO_V2,
            info.as_mut_ptr().cast(),
        )
    };
    assert_eq!(status, 0, "proc_pid_rusage reads this process's own usage");
    unsafe { info.assume_init() }.ri_phys_footprint
}

pub fn ballast_above(floor: u64) -> Vec<u8> {
    let page = 16 * 1024;
    let missing = floor.saturating_sub(footprint_bytes()) as usize + 16 * 1024 * 1024;
    let mut ballast = vec![0u8; missing];
    ballast.iter_mut().step_by(page).for_each(|byte| *byte = 1);
    std::hint::black_box(&ballast);
    ballast
}

fn find(menu: &NSMenu, title: &str) -> Option<(Retained<NSMenu>, isize)> {
    menu.itemArray()
        .iter()
        .enumerate()
        .find_map(|(index, item)| match item.submenu() {
            Some(submenu) => find(&submenu, title),
            None => (item.title().to_string() == title).then(|| (menu.retain(), index as isize)),
        })
}

pub fn choose_menu_item(title: &str) -> bool {
    let bar = crate::app::shared(main_thread())
        .mainMenu()
        .expect("the app installs its menu bar at launch");
    let (menu, index) =
        find(&bar, title).unwrap_or_else(|| panic!("the menu bar has no item named {title:?}"));
    menu.update();
    let enabled = menu
        .itemAtIndex(index)
        .expect("the item was just found")
        .isEnabled();
    if enabled {
        menu.performActionForItemAtIndex(index);
    }
    enabled
}

pub fn open_links(links: &[&str]) {
    crate::app::ensure(main_thread());
    let app = crate::app::shared(main_thread());
    let urls: Vec<Retained<NSURL>> = links
        .iter()
        .map(|link| NSURL::URLWithString(&NSString::from_str(link)).expect("tests open valid URLs"))
        .collect();
    let delegate = app.delegate().expect("the app has a delegate");
    delegate.application_openURLs(&app, &NSArray::from_retained_slice(&urls));
}
