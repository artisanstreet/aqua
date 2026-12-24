use std::ptr::NonNull;
use std::sync::Arc;

use aqua_protocol::{BadgeError, TaskbarBadge};
use block2::RcBlock;
use objc2_foundation::{NSError, NSInteger};
use objc2_user_notifications::{
    UNNotificationSetting, UNNotificationSettings, UNUserNotificationCenter,
};

pub fn set_badge(badge: Option<TaskbarBadge>) -> Result<(), BadgeError> {
    set_badge_reporting(badge, |error| eprintln!("aqua: {error}"))
}

pub fn set_badge_reporting(
    badge: Option<TaskbarBadge>,
    failed: impl Fn(BadgeError) + Send + Sync + 'static,
) -> Result<(), BadgeError> {
    if !objc2::available!(ios = 16.0) {
        return Err(BadgeError::Unsupported);
    }
    let count = badge.map_or(0, |badge| {
        NSInteger::try_from(badge.count).unwrap_or(NSInteger::MAX)
    });
    let failed = Arc::new(failed);
    let completed = RcBlock::new(move |error: *mut NSError| {
        if let Some(error) = unsafe { error.as_ref() } {
            failed(BadgeError::Native(format!(
                "iOS badge update failed ({} {})",
                error.domain(),
                error.code()
            )));
        } else if count > 0 {
            let failed = failed.clone();
            let checked = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
                match unsafe { settings.as_ref() }.badgeSetting() {
                    UNNotificationSetting::Enabled => {}
                    UNNotificationSetting::NotSupported => failed(BadgeError::Unsupported),
                    UNNotificationSetting::Disabled => failed(BadgeError::Native(
                        "iOS badge notifications are disabled".into(),
                    )),
                    other => failed(BadgeError::Native(format!(
                        "unrecognized iOS badge setting {}",
                        other.0
                    ))),
                }
            });
            UNUserNotificationCenter::currentNotificationCenter()
                .getNotificationSettingsWithCompletionHandler(&checked);
        }
    });
    UNUserNotificationCenter::currentNotificationCenter()
        .setBadgeCount_withCompletionHandler(count, Some(&completed));
    Ok(())
}
