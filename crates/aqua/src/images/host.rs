use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::sync::Arc;

use aqua_core::DisplayItem;
use aqua_core::{InputEvent, NodeId};
use aqua_protocol::{A11yActionRequest, AquaWindowId, ObservedWindowState, WindowEvent};
use aqua_protocol::{FrameReason, Instant};
use aqua_runtime::Runtime;

use super::residency::{
    ImageFrame, ImagePass, ImageResidency, ImageUpdates, Upload, Uploads, WindowKey,
};
use super::{ImageAssetError, ImageAssets};
use crate::desktop::{DesktopFailure, DesktopRequest};
use crate::{
    mailbox::Mailbox,
    runtime::{AppCtx, Application, ExternalFrame},
    ui_app::UiApp,
};

pub struct ManagedUiApp {
    ui: UiApp,
    residency: ImageResidency,
    mailbox: Mailbox<()>,
    chrome: Option<crate::app::ChromeAppearance>,
    windows: HashMap<WindowKey, WindowFrames>,
}

struct Prepared {
    at: Instant,
    deadline: Option<Instant>,
}

#[derive(Default)]
struct WindowFrames {
    prepared: Option<Prepared>,
    released: Vec<u64>,
}

fn runtime_of(ui: &UiApp, key: WindowKey) -> Option<&Runtime> {
    match key {
        None => Some(&**ui),
        Some(id) => ui.runtime_for(id),
    }
}

fn runtime_of_mut(ui: &mut UiApp, key: WindowKey) -> Option<&mut Runtime> {
    match key {
        None => Some(&mut **ui),
        Some(id) => ui.runtime_for_mut(id),
    }
}

impl ManagedUiApp {
    pub fn new(ui: UiApp, images: ImageAssets) -> Self {
        let mailbox = Mailbox::new(NonZeroUsize::MIN);
        let sender = mailbox.sender();
        let chrome = ui.scope().context::<crate::app::ChromeAppearance>();
        if let Some(chrome) = chrome {
            let notify = sender.clone();
            ui.scope()
                .effect1(&chrome.0, move |_| match notify.send(()) {
                    Ok(())
                    | Err(crate::mailbox::SendError::Full(()))
                    | Err(crate::mailbox::SendError::Closed(())) => {}
                });
        }
        let residency = ImageResidency::new(
            images,
            Arc::new(move || {
                let _ = sender.send(());
            }),
        );
        Self {
            ui,
            residency,
            mailbox,
            chrome,
            windows: HashMap::new(),
        }
    }
    fn sync_chrome(&mut self, ctx: &mut AppCtx, id: AquaWindowId) {
        if let Some(chrome) = self.chrome {
            let preference = chrome.0.get().preference();
            self.ui
                .set_appearance(preference, ctx.system_preferences().theme);
            ctx.request_window(aqua_protocol::WindowRequest::SetAppearance(id, preference))
                .expect("invariant: a typed appearance request is valid");
        }
    }

    pub fn ui(&self) -> &UiApp {
        &self.ui
    }
    pub fn ui_mut(&mut self) -> &mut UiApp {
        &mut self.ui
    }
    pub fn images(&self) -> &ImageAssets {
        self.residency.images()
    }
    pub fn gpu_image_bytes(&self) -> u64 {
        self.residency.gpu_image_bytes()
    }

    fn key_of(&self, id: AquaWindowId) -> WindowKey {
        match self.ui.is_root_window(id) {
            true => None,
            false => Some(id),
        }
    }

    pub fn take_released_images(&mut self) -> Vec<u64> {
        self.windows
            .get_mut(&None)
            .map(|window| std::mem::take(&mut window.released))
            .unwrap_or_default()
    }

    pub fn synchronize_images(&mut self, now: Instant) -> Result<Vec<ImageFrame>, ImageAssetError> {
        self.rgba_frames(None, now)
    }

    pub fn synchronize_images_for(
        &mut self,
        id: AquaWindowId,
        now: Instant,
    ) -> Result<Vec<ImageFrame>, ImageAssetError> {
        let key = self.key_of(id);
        self.rgba_frames(key, now)
    }

    fn rgba_frames(
        &mut self,
        key: WindowKey,
        now: Instant,
    ) -> Result<Vec<ImageFrame>, ImageAssetError> {
        let ImageUpdates { released, uploads } = self.upload(key, now);
        self.hold_released(key, released);
        uploads.map(|uploads| uploads.into_iter().map(Upload::rgba).collect())
    }

    fn hold_released(&mut self, key: WindowKey, released: Vec<u64>) {
        self.windows
            .entry(key)
            .or_default()
            .released
            .extend(released);
    }

    fn take_prepared(&mut self, key: WindowKey, now: Instant) -> Option<Prepared> {
        self.windows
            .get_mut(&key)
            .and_then(|window| window.prepared.take())
            .filter(|prepared| prepared.at == now)
    }

    fn upload(&mut self, window: WindowKey, now: Instant) -> ImageUpdates {
        runtime_of(&self.ui, window).map_or_else(ImageUpdates::none, |runtime| {
            self.residency
                .synchronize(ImagePass::Upload { window, runtime }, now)
                .updates
        })
    }

    fn build(
        &mut self,
        window: &ObservedWindowState,
        now: Instant,
        uploads: Uploads,
    ) -> (Option<Instant>, ImageUpdates) {
        let key = self.key_of(window.id);
        self.residency.images().flush_notifications();
        let next = self.ui.build_scene(window, now);
        let Some(runtime) = runtime_of_mut(&mut self.ui, key) else {
            return (next, ImageUpdates::none());
        };
        let frames = self.residency.synchronize(
            ImagePass::Build {
                window: key,
                runtime,
                focused: window.focused,
                uploads,
            },
            now,
        );
        self.ui.flush_scene_for(window.id);
        let next = next.into_iter().chain(frames.next.deadline(now)).min();
        (next, frames.updates)
    }
}

impl Application for ManagedUiApp {
    fn on_backdrop(&mut self, _: AquaWindowId, resolved: crate::window::ResolvedBackdrop) {
        if let Some(window) = self.ui.scope().context::<crate::services::WindowState>() {
            window.update(resolved);
        }
    }

    fn input_invalidation_epoch(&self, id: AquaWindowId) -> u64 {
        self.ui.input_invalidation_epoch(id)
    }

    fn color_profile(&self) -> aqua_core::ColorProfile {
        self.ui.color_profile()
    }

    fn color_profile_for(&self, id: AquaWindowId) -> aqua_core::ColorProfile {
        self.ui.color_profile_for(id)
    }

    fn on_click_settings(&mut self, settings: aqua_core::ClickSettings) {
        self.ui.on_click_settings(settings);
    }
    fn on_editing_conventions(&mut self, conventions: aqua_core::EditingConventions) {
        self.ui.on_editing_conventions(conventions);
    }
    fn on_scroll_physics(&mut self, physics: aqua_ui::scroll_gesture::ScrollPhysics) {
        self.ui.on_scroll_physics(physics);
    }
    fn on_start(&mut self, ctx: &mut AppCtx, id: AquaWindowId) {
        ctx.bind_mailbox(id, &self.mailbox);
        if let Some(platform) = self.ui.scope().context::<crate::services::Platform>() {
            if let Some(window) = self.ui.scope().context::<crate::services::WindowState>() {
                window.attach(ctx, id);
            }
            platform.bind(self.mailbox.sender());
            platform.dispatch(ctx, id);
        }
        self.sync_chrome(ctx, id);
        self.ui.on_start(ctx, id);
    }
    fn can_close(&mut self, ctx: &mut AppCtx, id: AquaWindowId) -> bool {
        self.ui.can_close(ctx, id)
    }
    fn on_wake(&mut self, ctx: &mut AppCtx, id: AquaWindowId) {
        self.residency.images().flush_notifications();
        let woken = !self.mailbox.drain().is_empty();
        if let Some(platform) = self.ui.scope().context::<crate::services::Platform>() {
            platform.dispatch(ctx, id);
        }
        if woken {
            self.sync_chrome(ctx, id);
            let frames = self
                .residency
                .synchronize(ImagePass::Wake { window: id }, ctx.now());
            for window in frames.windows_to_wake {
                ctx.request_frame(window, FrameReason::MEDIA);
            }
        }
        self.ui.on_wake(ctx, id);
    }
    fn on_frame_completed(&mut self, ctx: &mut AppCtx, id: AquaWindowId, sequence: u64) {
        self.ui.on_frame_completed(ctx, id, sequence);
    }
    fn cursor(&self) -> Option<aqua_core::CursorIcon> {
        None
    }
    fn cursor_for(&self, id: AquaWindowId) -> Option<aqua_core::CursorIcon> {
        self.ui.cursor_for(id)
    }
    fn touch_target(&self, id: AquaWindowId, at: aqua_core::Point) -> aqua_core::TouchTarget {
        self.ui.touch_target(id, at)
    }
    fn edit_menu(&self, id: AquaWindowId) -> Option<aqua_core::EditMenu> {
        self.ui.edit_menu(id)
    }
    fn a11y_nodes_for(
        &self,
        id: AquaWindowId,
    ) -> Option<(
        aqua_core::NodeId,
        aqua_core::NodeId,
        Vec<aqua_protocol::A11yNode>,
    )> {
        self.ui.a11y_nodes_for(id)
    }
    fn set_popup_surface(
        &mut self,
        id: AquaWindowId,
        surface: aqua_ui::overlay::PopupSurface,
    ) -> bool {
        self.ui.set_popup_surface(id, surface)
    }
    fn detached_popups(&self, id: AquaWindowId) -> Vec<aqua_runtime::DetachedPopup> {
        self.ui.detached_popups(id)
    }
    fn dismiss_detached_popups(&mut self, id: AquaWindowId) -> bool {
        self.ui.dismiss_detached_popups(id)
    }
    fn scene_item(&self, id: AquaWindowId, node: NodeId) -> Option<DisplayItem> {
        self.ui.scene_item(id, node)
    }
    fn reload_images(&mut self, id: AquaWindowId, layers: &[u64]) {
        let key = self.key_of(id);
        self.residency.reload(key, layers);
    }
    fn step_input(&mut self, id: AquaWindowId, input: aqua_protocol::RuntimeInput) {
        self.ui.step_input(id, input);
    }
    fn take_output(&mut self, id: AquaWindowId) -> aqua_protocol::RuntimeOutput {
        self.ui.take_output(id)
    }
    fn on_dialog(
        &mut self,
        ctx: &mut AppCtx,
        id: AquaWindowId,
        request: aqua_protocol::RequestId,
        outcome: aqua_protocol::DialogOutcome,
    ) {
        if self
            .ui
            .scope()
            .context::<crate::services::Platform>()
            .is_some_and(|platform| platform.finish(request, &outcome))
        {
            return;
        }
        self.ui.on_dialog(ctx, id, request, outcome);
    }
    fn on_desktop_failure(&mut self, failure: &DesktopFailure) {
        if let Some(platform) = self.ui.scope().context::<crate::services::Platform>() {
            platform.failed(failure.clone());
        }
    }
    fn on_window_request_error(
        &mut self,
        request: &aqua_protocol::WindowRequest,
        error: &aqua_protocol::window::WindowError,
    ) {
        match request {
            aqua_protocol::WindowRequest::SetBadge(..) => {
                self.on_desktop_failure(&DesktopFailure::new(
                    DesktopRequest::Badge,
                    error.to_string(),
                ));
            }
            _ => self.ui.on_window_request_error(request, error),
        }
    }
    fn on_window_event(&mut self, ctx: &mut AppCtx, id: AquaWindowId, event: &WindowEvent) {
        let key = self.key_of(id);
        match event {
            WindowEvent::ThemeChanged(_, scheme) => {
                if let Some(platform) = self.ui.scope().context::<crate::services::Platform>() {
                    platform.update(*scheme);
                }
                self.sync_chrome(ctx, id);
            }
            WindowEvent::PreferencesChanged(_, prefs) => {
                if let Some(platform) = self.ui.scope().context::<crate::services::Platform>() {
                    platform.update_preferences(prefs);
                }
                self.sync_chrome(ctx, id);
            }
            _ => {}
        }
        match event {
            WindowEvent::Focused(_, false) => {
                self.residency.pause(key);
            }
            WindowEvent::Destroyed(_) => {
                self.residency.forget(key);
                self.windows.remove(&key);
            }
            _ => {}
        }
        self.ui.on_window_event(ctx, id, event);
    }
    fn on_input(&mut self, ctx: &mut AppCtx, id: AquaWindowId, event: &InputEvent) {
        self.ui.on_input(ctx, id, event);
    }
    fn on_content_dropped(
        &mut self,
        ctx: &mut AppCtx,
        id: AquaWindowId,
        content: aqua_shell::services::DroppedContent,
        at: aqua_core::Point,
    ) {
        self.ui.on_content_dropped(ctx, id, content, at);
    }
    fn on_files_dropped(
        &mut self,
        ctx: &mut AppCtx,
        id: AquaWindowId,
        paths: &[std::path::PathBuf],
    ) {
        self.ui.on_files_dropped(ctx, id, paths);
    }
    fn on_files_dropped_at(
        &mut self,
        ctx: &mut AppCtx,
        id: AquaWindowId,
        paths: &[std::path::PathBuf],
        at: Option<aqua_core::Point>,
    ) {
        if let Some(platform) = self.ui.scope().context::<crate::services::Platform>() {
            platform.dropped_paths(paths, at);
        }
        self.ui.on_files_dropped_at(ctx, id, paths, at);
    }
    fn on_external_file_drag(
        &mut self,
        ctx: &mut AppCtx<'_>,
        id: AquaWindowId,
        event: &crate::runtime::ExternalFileDrag,
    ) {
        self.ui.on_external_file_drag(ctx, id, event);
    }
    fn on_a11y_action(&mut self, ctx: &mut AppCtx, id: AquaWindowId, request: &A11yActionRequest) {
        self.ui.on_a11y_action(ctx, id, request);
    }
    fn prepare_accessibility(
        &mut self,
        window: &ObservedWindowState,
        now: Instant,
    ) -> Option<Instant> {
        self.ui.prepare_accessibility(window, now)
    }
    fn externals(&mut self, frame: &mut ExternalFrame<'_>) {
        let key = self.key_of(frame.window.id);
        let (deadline, updates) = match self.take_prepared(key, frame.now) {
            Some(prepared) => (prepared.deadline, self.upload(key, frame.now)),
            None => self.build(frame.window, frame.now, Uploads::Now),
        };
        let window = self.windows.entry(key).or_default();
        window.prepared = Some(Prepared {
            at: frame.now,
            deadline,
        });
        for layer in window.released.drain(..).chain(updates.released) {
            frame.unregister_external(layer);
        }
        match updates.uploads {
            Ok(images) => {
                for image in images {
                    image.register(frame);
                }
            }
            Err(error) => eprintln!("aqua: {error}"),
        }
    }
    fn build_scene(&mut self, window: &ObservedWindowState, now: Instant) -> Option<Instant> {
        let key = self.key_of(window.id);
        if let Some(prepared) = self.take_prepared(key, now) {
            return prepared.deadline;
        }
        let (next, updates) = self.build(window, now, Uploads::Later);
        self.hold_released(key, updates.released);
        next
    }
    fn reactive_runtime(&self) -> Option<&aqua_reactive::Runtime> {
        Some(self.ui.runtime())
    }
    fn reactive_runtime_for(&self, id: AquaWindowId) -> Option<&aqua_reactive::Runtime> {
        self.ui.reactive_runtime_for(id)
    }
}
