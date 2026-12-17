use aqua_protocol::{BadgeError, TaskbarBadge};
use objc2_foundation::NSInteger;
use objc2_ui_kit::UIApplication;

pub fn set_badge(badge: Option<TaskbarBadge>) -> Result<(), BadgeError> {
    let count = badge.map_or(0, |badge| {
        NSInteger::try_from(badge.count).unwrap_or(NSInteger::MAX)
    });
    #[expect(
        deprecated,
        reason = "the replacement needs the notification centre and its permission prompt"
    )]
    UIApplication::sharedApplication(crate::window::marker()).setApplicationIconBadgeNumber(count);
    Ok(())
}
