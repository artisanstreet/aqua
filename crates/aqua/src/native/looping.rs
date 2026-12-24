use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use aqua_core::InputEvent;
use aqua_protocol::window::Titlebar;
use aqua_protocol::{
    AquaWindowId, FrameReason, LogicalSize, ObservedWindowState, ThemePreference, WindowEvent,
    WindowOptions, WindowRequest,
};
use aqua_protocol::{CaptionControl, DialogOutcome, Instant, RequestId, RuntimeInput};
use aqua_shell::{
    Chrome, FileDrag, Handler, ShellError, ShellEvent, WindowKind, WindowOptions as ShellOptions,
};

#[cfg(target_os = "macos")]
use super::attach_appkit::Desktop;
#[cfg(target_os = "ios")]
use super::attach_uikit::Desktop;
#[cfg(target_os = "linux")]
use super::attach_wayland::Desktop;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use super::debug_panel::{DebugPanel, Routed};
use super::gpu;
#[cfg(windows)]
use super::hook::TsfHook;
use super::inspector::HostInspector;
use super::platform::shell::{self, dialogs::DialogJob, Window};
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
use super::popups::NativePopups;
use super::wakes::{self, WakeLedger};
use crate::coalesce::{merge, Coalescible, Held, Merge};
use crate::runtime::{Application, Aqua, ExternalFileDrag};
use crate::zoom::NativeChrome;

const FILE_DROP_IDLE: Duration = Duration::from_millis(30);

pub(super) struct Host<A: Application> {
    pub(super) aqua: Aqua,
    pub(super) app: A,
    pub(super) shell: HashMap<AquaWindowId, Window>,
    dialogs: Vec<(AquaWindowId, RequestId, DialogJob)>,
    pub(super) inspector: Option<HostInspector>,
    pending: Option<Held>,
    resizes: HashMap<AquaWindowId, (u32, u32)>,
    occlusion: HashMap<AquaWindowId, Occlusion>,
    displays: HashMap<AquaWindowId, aqua_protocol::monitor::DisplayInfo>,
    wakes: Option<WakeLedger>,
    file_drop_pending: Vec<AquaWindowId>,
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    pub(super) popups: NativePopups,
    #[cfg(any(target_os = "linux", target_vendor = "apple"))]
    pub(super) desktop: Desktop,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    debug_panel: Option<DebugPanel>,
}

#[derive(Default, Clone, Copy)]
struct Occlusion {
    minimized: bool,
    covered: bool,
}

impl Occlusion {
    fn hidden(self) -> bool {
        self.minimized || self.covered
    }
}

pub(super) fn render_when_covered() -> bool {
    std::env::var_os("AQUA_RENDER_WHEN_COVERED").is_some_and(|value| value == "1")
}

fn shell_options(options: &WindowOptions, aqua: &Aqua) -> ShellOptions {
    let titlebar = options.effective_titlebar();
    let chrome = match titlebar {
        Titlebar::Native => Chrome::Native,
        Titlebar::Overlay | Titlebar::Hidden => Chrome::Custom,
    };
    let dark = match options.theme {
        ThemePreference::Dark => true,
        ThemePreference::Light => false,
        ThemePreference::Unknown => aqua.preferences().theme == ThemePreference::Dark,
    };
    ShellOptions {
        title: options.title.clone(),
        logical_size: (options.inner_size.width, options.inner_size.height),
        min_logical_size: options.min_size.map(|size| (size.width, size.height)),
        max_logical_size: options.max_size.map(|size| (size.width, size.height)),
        position: None,
        kind: WindowKind::Normal,
        chrome,
        titlebar_height: options.titlebar_height,
        caption_buttons: !matches!(titlebar, Titlebar::Hidden),
        material: aqua.config().effective_material(aqua.preferences()),
        dark,
        topmost: false,
        owner: None,
        resizable: options.resizable,
        minimizable: options.minimizable,
        maximizable: options.maximizable,
        closable: options.closable,
        visible: false,
        alpha_surface: options.transparent,
        app_id: aqua.config().app_id.clone(),
    }
}

fn message_label(event: &ShellEvent) -> &'static str {
    match event {
        ShellEvent::Resized { .. } => "resized",
        ShellEvent::InsetsChanged(_) => "insets",
        ShellEvent::PostureChanged(_) => "posture",
        ShellEvent::OpenUrl(_) => "open-url",
        ShellEvent::TextDismissed => "text-dismissed",
        ShellEvent::Moved { .. } => "moved",
        ShellEvent::ScaleChanged { .. } => "scale",
        ShellEvent::DisplayChanged => "display",
        ShellEvent::CloseRequested => "close",
        ShellEvent::Focused(_) => "focus",
        ShellEvent::Minimized(_) => "minimized",
        ShellEvent::Covered(_) => "covered",
        ShellEvent::Maximized(_) => "maximized",
        ShellEvent::Fullscreen(_) => "fullscreen",
        ShellEvent::Input(_) => "input",
        ShellEvent::HardwareKey(_) => "hardware-key",
        ShellEvent::FileDrag(_) => "file-drag",
        ShellEvent::ContentDropped { .. } => "content-dropped",
        ShellEvent::PointerEntered | ShellEvent::PointerLeft => "pointer-edge",
        ShellEvent::CaptionHover(_) => "caption-hover",
        ShellEvent::RawMouse { .. } => "raw-mouse",
        ShellEvent::PreferencesChanged => "preferences",
        ShellEvent::Redraw => "redraw",
        ShellEvent::Destroyed => "destroyed",
    }
}

fn logical(window: Window) -> (LogicalSize, f64) {
    let scale = window.scale();
    let (width, height) = window.inner_size();
    (
        LogicalSize::new(f64::from(width) / scale, f64::from(height) / scale),
        scale,
    )
}

impl<A: Application + 'static> Host<A> {
    fn occlude(&mut self, id: AquaWindowId, change: impl FnOnce(&mut Occlusion)) {
        let state = self.occlusion.entry(id).or_default();
        let before = state.hidden();
        change(state);
        let after = state.hidden();
        if before != after {
            self.window_event(id, WindowEvent::Occluded(id, after));
        }
    }

    fn create_window(&mut self, options: WindowOptions) -> Result<AquaWindowId, String> {
        options.validated().map_err(|e| format!("{e:?}"))?;
        super::startup_mark("window_create_begin");
        let window = Window::create(&shell_options(&options, &self.aqua))
            .map_err(|error: ShellError| error.to_string())?;
        super::startup_mark("window_created");
        let id = window.id();
        let (inner, scale) = logical(window);
        let observed = ObservedWindowState {
            id,
            title: options.title.clone(),
            inner_size: inner,
            scale_factor: scale,
            zoom: 1.0,
            focused: false,
            visible: true,
            occluded: false,
            maximized: window.is_maximized(),
            fullscreen: false,
        };
        let native = self.native_window(window);
        self.aqua.add_native_window(
            observed.clone(),
            native.clone(),
            NativeChrome {
                min_size: options.min_size,
                max_size: options.max_size,
            },
        );
        self.confirm_constraints(native.as_ref(), &options);
        self.shell.insert(id, window);
        if cfg!(target_os = "linux") {
            window.enable_file_drop();
        } else {
            self.file_drop_pending.push(id);
        }
        self.rebind_waker();
        self.attach(id, window, &observed, &options);
        self.aqua.apply_backdrop(&mut self.app, id);
        self.aqua.dispatch_start(&mut self.app, id);
        #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
        self.offer_popup_surface(id);
        self.observe_display(id);
        super::startup_mark("app_started");
        self.aqua.scheduler.request_frame(id, FrameReason::EXPOSE);
        Ok(id)
    }

    fn confirm_constraints(
        &mut self,
        native: &dyn crate::native_window::NativeWindow,
        options: &WindowOptions,
    ) {
        let max_size = options
            .max_size
            .map(|size| native.set_max_logical_size(Some(size)));
        let closable = (!options.closable).then(|| native.set_closable(false));
        let request = WindowRequest::Create(options.clone());
        for error in [max_size, closable]
            .into_iter()
            .flatten()
            .filter_map(Result::err)
        {
            self.app.on_window_request_error(&request, &error);
        }
    }

    fn enable_file_drop_when_idle(&mut self, now: Instant, next: Option<Instant>) {
        let idle = next.is_none_or(|at| at.saturating_duration_since(now) > FILE_DROP_IDLE);
        if self.aqua.frames_presented == 0 || !idle {
            return;
        }
        let pending = std::mem::take(&mut self.file_drop_pending);
        pending
            .into_iter()
            .filter_map(|id| self.shell.get(&id))
            .for_each(|window| window.enable_file_drop());
    }

    fn publish_inspector(&self) {
        let Some(inspector) = &self.inspector else {
            return;
        };
        let stats = self
            .aqua
            .windows
            .values()
            .find_map(|record| record.link.as_ref())
            .map(|link| link.stats());
        if let Some(stats) = stats {
            inspector.publish_stats(stats);
        }
    }

    fn rebind_waker(&mut self) {
        let waker = self.shell.values().next().map(|window| window.waker());
        self.aqua
            .inbox()
            .set_waker(waker.map(|waker| Arc::new(move || waker.wake()) as crate::inbox::Waker));
    }

    fn process_requests(&mut self) {
        let creates = self.aqua.dispatch_window_requests(&mut self.app);
        for options in creates {
            if let Err(message) = self.create_window(options.clone()) {
                self.aqua.render_errors += 1;
                let error = aqua_protocol::window::WindowError::Native(message);
                self.app
                    .on_window_request_error(&WindowRequest::Create(options), &error);
            }
        }
        self.reap_closed();
        while let Some((id, request, spec)) = self.aqua.dialogs.pop_front() {
            let owner = self.shell.get(&id).copied();
            let waker = owner.or_else(|| self.shell.values().next().copied());
            let Some(waker) = waker.map(|window| window.waker()) else {
                continue;
            };
            match shell::dialogs::open(&spec, owner, waker) {
                Ok(job) => self.dialogs.push((id, request, job)),
                Err(error) => {
                    let outcome = DialogOutcome::Failed(error.to_string());
                    zone!("aqua.on_dialog");
                    self.aqua
                        .with_ctx(|ctx| self.app.on_dialog(ctx, id, request, outcome));
                }
            }
        }
    }

    fn poll_dialogs(&mut self) {
        let mut finished = Vec::new();
        self.dialogs.retain(|(id, request, job)| match job.poll() {
            Some(result) => {
                finished.push((*id, *request, result));
                false
            }
            None => true,
        });
        for (id, request, result) in finished {
            let outcome = match result {
                Ok(paths) if paths.is_empty() => DialogOutcome::Dismissed,
                Ok(paths) => DialogOutcome::Chosen(
                    paths
                        .into_iter()
                        .map(|path| path.to_string_lossy().into_owned())
                        .collect(),
                ),
                Err(error) => DialogOutcome::Failed(error.to_string()),
            };
            zone!("aqua.on_dialog");
            self.aqua
                .with_ctx(|ctx| self.app.on_dialog(ctx, id, request, outcome));
        }
    }

    fn reap_closed(&mut self) {
        let gone: Vec<_> = self
            .shell
            .keys()
            .filter(|id| !self.aqua.windows.contains_key(id))
            .copied()
            .collect();
        for id in gone {
            if let Some(window) = self.shell.remove(&id) {
                #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
                self.sync_popups();
                window.destroy();
            }
        }
        self.rebind_waker();
        if self.aqua.windows.is_empty() && !self.aqua.config().headless {
            shell::quit();
        }
    }

    fn window_event(&mut self, id: AquaWindowId, event: WindowEvent) {
        self.aqua.dispatch_window_event(&mut self.app, id, &event);
        self.reap_closed();
    }

    fn observe_display(&mut self, id: AquaWindowId) {
        let display = self
            .aqua
            .windows
            .get(&id)
            .and_then(|record| record.native.as_ref())
            .and_then(|native| native.display());
        if let Some(display) = display
            && self.displays.get(&id) != Some(&display)
        {
            self.displays.insert(id, display.clone());
            self.window_event(id, WindowEvent::DisplayChanged(id, display));
        }
    }

    fn file_drag(&mut self, id: AquaWindowId, drag: FileDrag, scale: f64) {
        let _ = scale;
        let event = match &drag {
            FileDrag::Enter { paths, position } => Some(ExternalFileDrag::Enter {
                paths: paths.clone(),
                position: *position,
            }),
            FileDrag::Over { position } => Some(ExternalFileDrag::Move {
                position: *position,
            }),
            FileDrag::Leave => Some(ExternalFileDrag::Exit),
            FileDrag::Drop { position, .. } => Some(ExternalFileDrag::Submit {
                position: *position,
            }),
        };
        if let Some(event) = event {
            let event = self.aqua.zoom_of(id).file_drag(&event);
            self.aqua
                .dispatch_attributed_input(&mut self.app, id, true, |app, ctx| {
                    app.on_external_file_drag(ctx, id, &event)
                });
            self.aqua.flush_output(&mut self.app, id);
        }
        if let FileDrag::Drop { paths, position } = drag {
            self.aqua
                .dispatch_file_drop_at(&mut self.app, id, &paths, Some(position));
        }
    }

    fn caption_hover(&mut self, id: AquaWindowId, control: Option<CaptionControl>) {
        self.app.step_input(
            id,
            RuntimeInput::Shell(aqua_protocol::ShellEvent::CaptionHover {
                window: id,
                control,
            }),
        );
        self.aqua
            .with_ctx(|ctx| self.app.on_caption_hover(ctx, id, control));
        self.aqua.flush_output(&mut self.app, id);
    }

    fn flush_pending(&mut self) {
        if let Some(held) = self.pending.take() {
            self.input(held.window, held.input.into_input());
        }
    }

    fn dispatch_resizes(&mut self, gated_at: Option<Instant>) {
        let ids: Vec<AquaWindowId> = self.resizes.keys().copied().collect();
        for id in ids {
            let gated = gated_at.is_some_and(|now| {
                self.aqua
                    .scheduler
                    .resize_gate(id)
                    .is_some_and(|gate| now < gate)
            });
            if gated {
                continue;
            }
            let Some((width, height)) = self.resizes.remove(&id) else {
                continue;
            };
            let scale = self.shell.get(&id).map_or(1.0, |window| window.scale());
            let size = LogicalSize::new(f64::from(width) / scale, f64::from(height) / scale);
            self.window_event(id, WindowEvent::Resized(id, size));
            #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
            self.offer_popup_surface(id);
        }
    }

    fn queue(&mut self, next: Held) {
        match self.pending.take() {
            None => self.pending = Some(next),
            Some(held) => match merge(held, next) {
                Merge::Merged(merged) => self.pending = Some(merged),
                Merge::Split(held, next) => {
                    self.pending = Some(held);
                    self.flush_pending();
                    self.pending = Some(next);
                }
            },
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn open_debug_panel(&mut self) {
        match DebugPanel::open(&self.aqua) {
            Ok(panel) => self.debug_panel = Some(panel),
            Err(error) => eprintln!("aqua: the debug panel window did not open: {error}"),
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn route_debug_panel(&mut self, id: AquaWindowId, event: &ShellEvent) -> bool {
        let Some(panel) = &self.debug_panel else {
            return false;
        };
        match panel.route(id, event) {
            Routed::Elsewhere => false,
            Routed::Handled => true,
            Routed::Closed => {
                if let Some(panel) = self.debug_panel.take() {
                    panel.close();
                }
                true
            }
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn observe_debug_panel(&mut self) {
        let Some(panel) = &self.debug_panel else {
            return;
        };
        if !panel.running() {
            if let Some(panel) = self.debug_panel.take() {
                panel.close();
            }
            return;
        }
        let watched = crate::debug::watched()
            .and_then(|watched| AquaWindowId::new(watched.hwnd as u64))
            .and_then(|id| {
                let window = *self.shell.get(&id)?;
                let size = self.aqua.windows.get(&id)?.observed.inner_size;
                Some((
                    window,
                    aqua_core::Size {
                        w: size.width as f32,
                        h: size.height as f32,
                    },
                ))
            });
        panel.observe(watched);
    }

    fn input(&mut self, id: AquaWindowId, input: InputEvent) {
        if matches!(input, InputEvent::PointerDown(..))
            && let Some(native) = self
                .aqua
                .windows
                .get(&id)
                .and_then(|record| record.native.clone())
        {
            self.app.on_click_settings(native.click_settings());
        }
        self.aqua.dispatch_input(&mut self.app, id, &input);
    }
}

#[cfg(any(target_os = "linux", target_vendor = "apple"))]
impl<A: Application + 'static> Host<A> {
    fn follow_preferences(&mut self) {
        if !self.desktop.preferences_changed() {
            return;
        }
        let ids: Vec<AquaWindowId> = self.shell.keys().copied().collect();
        ids.into_iter()
            .for_each(|id| Handler::window_event(self, id, ShellEvent::PreferencesChanged));
    }
}

impl<A: Application + 'static> Handler for Host<A> {
    fn window_event(&mut self, id: aqua_protocol::WindowId, event: ShellEvent) {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if self.route_debug_panel(id, &event) {
            return;
        }
        #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
        let Some((id, event)) = self.popup_event(id, event) else {
            return;
        };
        if !self.aqua.windows.contains_key(&id) {
            return;
        }
        let scale = self.shell.get(&id).map_or(1.0, |window| window.scale());
        if let ShellEvent::Input(input) = &event
            && let Some(input) = Coalescible::classify(input)
        {
            self.queue(Held { window: id, input });
            return;
        }
        self.flush_pending();
        if let Some(ledger) = &mut self.wakes {
            ledger.message(message_label(&event));
        }
        if !matches!(
            event,
            ShellEvent::Resized { .. }
                | ShellEvent::Maximized(_)
                | ShellEvent::Fullscreen(_)
                | ShellEvent::Moved { .. }
                | ShellEvent::DisplayChanged
                | ShellEvent::Redraw
                | ShellEvent::Covered(_)
                | ShellEvent::Minimized(_)
                | ShellEvent::PointerEntered
                | ShellEvent::PointerLeft
                | ShellEvent::RawMouse { .. }
        ) {
            self.dispatch_resizes(None);
        }
        match event {
            ShellEvent::Resized { width, height } if width > 0 && height > 0 => {
                self.resizes.insert(id, (width, height));
                self.observe_display(id);
            }
            ShellEvent::Resized { .. } => {}
            ShellEvent::ScaleChanged { scale } => {
                self.window_event(id, WindowEvent::ScaleChanged(id, scale));
                self.observe_display(id);
                #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
                self.offer_popup_surface(id);
            }
            ShellEvent::InsetsChanged(insets) => {
                self.window_event(id, WindowEvent::InsetsChanged(id, insets))
            }
            ShellEvent::PostureChanged(posture) => {
                self.window_event(id, WindowEvent::PostureChanged(id, posture))
            }
            ShellEvent::OpenUrl(url) => self.aqua.dispatch_open_url(&mut self.app, id, &url),
            ShellEvent::TextDismissed => {
                self.aqua
                    .dispatch_text_exit(&mut self.app, id, aqua_core::TextExit::Dismissed);
            }
            ShellEvent::Moved { .. } | ShellEvent::DisplayChanged => {
                self.observe_display(id);
                #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
                {
                    self.offer_popup_surface(id);
                    self.follow_owner(id);
                }
            }
            ShellEvent::CloseRequested => self.window_event(id, WindowEvent::CloseRequested(id)),
            ShellEvent::Destroyed => {
                self.occlusion.remove(&id);
                self.displays.remove(&id);
                self.resizes.remove(&id);
                self.window_event(id, WindowEvent::Destroyed(id))
            }
            ShellEvent::Focused(focused) => {
                #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
                if !focused {
                    self.dismiss_popups(id);
                }
                self.window_event(id, WindowEvent::Focused(id, focused))
            }
            ShellEvent::Minimized(minimized) => {
                #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
                if minimized {
                    self.dismiss_popups(id);
                }
                self.occlude(id, |state| state.minimized = minimized)
            }
            ShellEvent::Covered(covered) => self.occlude(id, |state| {
                state.covered = covered && !render_when_covered()
            }),
            ShellEvent::Maximized(maximized) => {
                if let Some(record) = self.aqua.windows.get_mut(&id) {
                    record.observed.maximized = maximized;
                }
            }
            ShellEvent::Fullscreen(fullscreen) => {
                self.window_event(id, WindowEvent::Fullscreen(id, fullscreen))
            }
            ShellEvent::Input(input) => self.input(id, input),
            ShellEvent::HardwareKey(key) => {
                self.aqua.dispatch_hardware_key(&mut self.app, id, key);
            }
            ShellEvent::FileDrag(drag) => self.file_drag(id, drag, scale),
            ShellEvent::ContentDropped { content, position } => {
                let at = self.aqua.zoom_of(id).inward_point(position);
                self.aqua
                    .dispatch_attributed_input(&mut self.app, id, true, |app, ctx| {
                        app.on_content_dropped(ctx, id, content, at);
                    });
                self.aqua.flush_output(&mut self.app, id);
            }
            ShellEvent::PreferencesChanged => {
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                self.aqua.follow_desktop_text(shell::prefs::text());
                let prefs = shell::prefs::query();
                let scheme = prefs.theme;
                self.aqua.prefs = prefs.clone();
                self.window_event(id, WindowEvent::PreferencesChanged(id, prefs));
                self.window_event(id, WindowEvent::ThemeChanged(id, scheme));
            }
            ShellEvent::Redraw => self.aqua.scheduler.request_frame(id, FrameReason::EXPLICIT),
            ShellEvent::PointerLeft => self.input(id, InputEvent::PointerLeft),
            ShellEvent::PointerEntered | ShellEvent::RawMouse { .. } => {}
            ShellEvent::CaptionHover(control) => self.caption_hover(id, control),
        }
    }

    fn woken(&mut self) {
        if let Some(ledger) = &mut self.wakes {
            ledger.woken();
        }
        self.flush_pending();
        #[cfg(any(target_os = "linux", target_vendor = "apple"))]
        self.follow_preferences();
        #[cfg(target_os = "linux")]
        self.report_failures();
        #[cfg(target_os = "linux")]
        shell::instance::deliver();
        #[cfg(target_os = "ios")]
        for (request, error) in super::window_uikit::badge_failures() {
            self.app.on_window_request_error(&request, &error);
        }
        self.aqua.pump_inbox(&mut self.app);
    }

    fn tick(&mut self, now: Instant) -> Option<Instant> {
        self.aqua.wakeups += 1;
        let presented_before = self.aqua.frames_presented;
        self.flush_pending();
        aqua_core::checkpoint::reach();
        self.dispatch_resizes(Some(now));
        aqua_core::checkpoint::reach();
        self.aqua.drain_text(&mut self.app);
        self.aqua.advance_touches(&mut self.app, now);
        aqua_core::checkpoint::reach();
        self.aqua.draw_input_frames(&mut self.app, now);
        aqua_core::checkpoint::reach();
        self.aqua.pump_inbox(&mut self.app);
        aqua_core::checkpoint::reach();
        self.process_requests();
        self.poll_dialogs();
        aqua_core::checkpoint::reach();
        self.aqua.draw_ready(&mut self.app, now);
        #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
        self.sync_popups();
        aqua_core::checkpoint::reach();
        self.aqua.report_host_stats();
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        self.observe_debug_panel();
        self.publish_inspector();
        if self.aqua.quit_requested() {
            shell::quit();
            return None;
        }
        if self
            .aqua
            .smoke_deadline
            .is_some_and(|deadline| std::time::Instant::now() >= deadline)
        {
            eprintln!(
                "aqua: smoke report: wakeups={} presented_frames={} render_errors={}",
                self.aqua.wakeups, self.aqua.frames_presented, self.aqua.render_errors
            );
            shell::quit();
            return None;
        }
        let smoke = self
            .aqua
            .smoke_deadline
            .map(|deadline| now + deadline.saturating_duration_since(std::time::Instant::now()));
        let dialogs = (!self.dialogs.is_empty()).then(|| now + Duration::from_millis(50));
        let resize_gate = self
            .resizes
            .keys()
            .filter_map(|id| self.aqua.scheduler.resize_gate(*id))
            .min();
        let next = [self.aqua.next_wake(now), smoke, dialogs, resize_gate]
            .into_iter()
            .flatten()
            .min();
        self.enable_file_drop_when_idle(now, next);
        let presented = self.aqua.frames_presented != presented_before;
        if let Some(ledger) = &mut self.wakes {
            ledger.tick(now, presented, next);
        }
        next
    }
}

fn start<A: Application + 'static>(mut aqua: Aqua, app: A) -> Result<Host<A>, String> {
    gpu::prewarm();
    aqua_core::checkpoint::install(shell::pump_sent_messages);
    super::opt_out_of_throttling();
    super::raise_thread_priority();
    aqua.mark_native_loop();
    let inbox = aqua.inbox();
    aqua.align_clock(shell::now());
    let options = aqua.config().window.clone();
    #[cfg(target_os = "linux")]
    let desktop = Desktop::new(aqua.config().app_id.clone(), aqua.preferences().clone());
    #[cfg(target_vendor = "apple")]
    let desktop = Desktop::new(aqua.config().app_id.clone());
    let mut host = Host {
        aqua,
        app,
        shell: HashMap::new(),
        dialogs: Vec::new(),
        inspector: HostInspector::from_env(),
        pending: None,
        resizes: HashMap::new(),
        occlusion: HashMap::new(),
        displays: HashMap::new(),
        wakes: wakes::enabled().then(|| WakeLedger::new(inbox)),
        file_drop_pending: Vec::new(),
        #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
        popups: NativePopups::default(),
        #[cfg(any(target_os = "linux", target_vendor = "apple"))]
        desktop,
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        debug_panel: None,
    };
    host.app.on_editing_conventions(crate::keys::conventions());
    host.app
        .on_scroll_physics(aqua_ui::scroll_gesture::ScrollPhysics::native());
    super::startup_mark("host_ready");
    #[cfg(windows)]
    shell::set_message_hook(TsfHook::new());
    super::startup_mark("hook_set");
    if let Err(message) = host.create_window(options.clone()) {
        let error = aqua_protocol::window::WindowError::Native(message.clone());
        host.app
            .on_window_request_error(&WindowRequest::Create(options), &error);
        return Err(format!("startup window failed: {message}"));
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if crate::debug::panel() {
        host.open_debug_panel();
    }
    Ok(host)
}

#[cfg(not(target_os = "ios"))]
pub fn run<A: Application + 'static>(aqua: Aqua, app: A) -> Result<(), String> {
    #[cfg(windows)]
    if shell::dialogs::run_helper_if_requested() {
        return Ok(());
    }
    shell::run(start(aqua, app)?).map_err(|error| error.to_string())
}

#[cfg(target_os = "ios")]
pub fn run<A: Application + 'static>(aqua: Aqua, app: A) -> Result<(), String> {
    shell::launch(move || start(aqua, app))
}
