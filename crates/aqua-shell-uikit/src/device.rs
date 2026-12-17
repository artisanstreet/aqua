use objc2_ui_kit::UIDevice;

#[must_use]
pub fn name() -> String {
    UIDevice::currentDevice(crate::window::marker())
        .name()
        .to_string()
}
