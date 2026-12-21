use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use aqua_core::{ClickSettings, Reading, Srgba8};
use aqua_protocol::prefs::{PrefState, PreferenceSource, SystemPrefs, TextScale};
use aqua_protocol::shell::ColorScheme;
use objc2::rc::Retained;
use objc2::{define_class, msg_send, sel, MainThreadOnly};
use objc2_foundation::{MainThreadMarker, NSNotification, NSNotificationCenter, NSObject};
use objc2_ui_kit::{
    UIAccessibilityDarkerSystemColorsEnabled,
    UIAccessibilityDarkerSystemColorsStatusDidChangeNotification,
    UIAccessibilityIsReduceMotionEnabled, UIAccessibilityIsReduceTransparencyEnabled,
    UIAccessibilityReduceMotionStatusDidChangeNotification,
    UIAccessibilityReduceTransparencyStatusDidChangeNotification, UIColor,
    UIContentSizeCategoryDidChangeNotification, UIFont, UIFontTextStyleBody, UITraitCollection,
    UIUserInterfaceStyle,
};

pub use aqua_protocol::prefs::{prefers_opaque_frame, should_reduce_motion};

pub type Wake = Arc<dyn Fn() + Send + Sync>;

const BODY_POINTS: f64 = 17.0;

fn state(on: bool) -> PrefState {
    match on {
        true => PrefState::On,
        false => PrefState::Off,
    }
}

fn theme() -> ColorScheme {
    let style = crate::state::system_style().unwrap_or_else(|| unsafe {
        UITraitCollection::currentTraitCollection().userInterfaceStyle()
    });
    match style {
        UIUserInterfaceStyle::Dark => ColorScheme::Dark,
        UIUserInterfaceStyle::Light => ColorScheme::Light,
        _ => ColorScheme::Unknown,
    }
}

fn text_scale() -> TextScale {
    let body = unsafe { UIFont::preferredFontForTextStyle(UIFontTextStyleBody).pointSize() };
    TextScale::from_percent((body / BODY_POINTS * 100.0).round() as u32)
}

fn accent() -> Reading<Srgba8> {
    let tint = crate::state::front()
        .and_then(|id| crate::state::window(id, |window| window.native.clone()))
        .flatten()
        .and_then(|window| window.tintColor())
        .unwrap_or_else(|| {
            if objc2::available!(ios = 15.0) {
                UIColor::tintColor()
            } else {
                UIColor::systemBlueColor()
            }
        });
    let traits = crate::state::scene().map_or_else(
        || unsafe { UITraitCollection::currentTraitCollection() },
        |connected| connected.scene.traitCollection(),
    );
    let tint = tint.resolvedColorWithTraitCollection(&traits);
    let [mut red, mut green, mut blue, mut alpha] = [0.0; 4];
    match unsafe { tint.getRed_green_blue_alpha(&mut red, &mut green, &mut blue, &mut alpha) } {
        true => Reading::Reported(Srgba8(
            [red, green, blue, alpha]
                .map(|component| (component.clamp(0.0, 1.0) * 255.0).round() as u8),
        )),
        false => Reading::NotReported,
    }
}

fn system() -> SystemPrefs {
    SystemPrefs {
        reduce_motion: state(UIAccessibilityIsReduceMotionEnabled()),
        reduce_transparency: state(UIAccessibilityIsReduceTransparencyEnabled()),
        high_contrast: state(UIAccessibilityDarkerSystemColorsEnabled()),
        forced_colors: aqua_protocol::prefs::ForcedColors::Unknown,
        accent: accent(),
        text_scale: text_scale(),
        theme: theme(),
        source: PreferenceSource::UIKit,
    }
}

pub fn query() -> SystemPrefs {
    match MainThreadMarker::new() {
        Some(_) => system(),
        None => SystemPrefs::fallback(),
    }
    .with_overrides(|name| std::env::var(name).ok())
}

pub fn click_settings() -> ClickSettings {
    ClickSettings::default()
}

static CHANGED: AtomicBool = AtomicBool::new(false);

pub fn take_changed() -> bool {
    CHANGED.swap(false, Ordering::AcqRel)
}

struct Following {
    wake: Wake,
    seen: SystemPrefs,
}

thread_local! {
    static FOLLOWING: RefCell<Option<Following>> = const { RefCell::new(None) };
}

pub(crate) fn changed() {
    let now = system();
    let wake = FOLLOWING.with_borrow_mut(|following| {
        let following = following.as_mut()?;
        let moved = now != following.seen;
        following.seen = now;
        moved.then(|| following.wake.clone())
    });
    if let Some(wake) = wake {
        CHANGED.store(true, Ordering::Release);
        wake();
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AquaPreferenceObserver"]
    struct Observer;

    impl Observer {
        #[unsafe(method(preferencesChanged:))]
        fn preferences_changed(&self, _notification: &NSNotification) {
            changed();
        }
    }
);

fn observe(mtm: MainThreadMarker) {
    let observer: Retained<Observer> = unsafe { msg_send![Observer::alloc(mtm), init] };
    let center = NSNotificationCenter::defaultCenter();
    let names = unsafe {
        [
            UIAccessibilityReduceMotionStatusDidChangeNotification,
            UIAccessibilityReduceTransparencyStatusDidChangeNotification,
            UIAccessibilityDarkerSystemColorsStatusDidChangeNotification,
            UIContentSizeCategoryDidChangeNotification,
        ]
    };
    for name in names {
        unsafe {
            center.addObserver_selector_name_object(
                &observer,
                sel!(preferencesChanged:),
                Some(name),
                None,
            );
        }
    }
    let _immortal = Retained::into_raw(observer);
}

pub fn follow_changes(wake: Wake) {
    let mtm = MainThreadMarker::new()
        .expect("invariant: preference changes are followed from the main thread");
    let first = FOLLOWING.with_borrow_mut(|following| {
        let first = following.is_none();
        *following = Some(Following {
            wake,
            seen: system(),
        });
        first
    });
    if first {
        observe(mtm);
    }
}
