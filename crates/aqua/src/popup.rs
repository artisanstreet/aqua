use std::collections::HashSet;
use std::rc::Rc;
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
use std::time::Duration;

use aqua_core::{CursorIcon, DisplayItem, Rect};
use aqua_motion::{MotionCommand, TrackId};
use aqua_protocol::{AquaWindowId, FrameReason, RenderCommand, RenderEvent, RuntimeInput};
use aqua_runtime::DetachedPopup;
use aqua_ui::overlay::{OverlayId, PopupSurface};

use crate::native_window::NativeWindow;
use crate::render::detach::{snapped, Mirror, MotionLedger, Withheld};
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
use crate::render::link::InitFactory;
use crate::render::link::{ExternalUpdate, RenderLink};
use crate::runtime::{Application, Aqua};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PopupFrame {
    pub(crate) overlay: OverlayId,
    pub(crate) frame: Rect,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    AwaitingFrame,
    Presented,
}

struct PopupLink {
    overlay: OverlayId,
    window: AquaWindowId,
    native: Rc<dyn NativeWindow>,
    link: RenderLink,
    stage: Stage,
    viewport: Option<(aqua_core::Size, f32)>,
    mirror: Mirror,
    followed: HashSet<TrackId>,
    images: HashSet<u64>,
}

fn image_layer(item: &DisplayItem) -> Option<u64> {
    match item {
        DisplayItem::Image { layer, .. } | DisplayItem::External { layer, .. } => Some(*layer),
        _ => None,
    }
}

impl PopupLink {
    fn follow(
        &mut self,
        popup: DetachedPopup,
        scale: f32,
        ledger: &MotionLedger,
        motion: &[MotionCommand],
    ) -> Vec<u64> {
        let frame = snapped(popup.ink, scale);
        let viewport = (frame.size(), scale);
        let mut commands = Vec::new();
        if self.viewport.replace(viewport) != Some(viewport) {
            commands.push(RenderCommand::Viewport {
                size: viewport.0,
                scale,
            });
        }
        let missing: Vec<u64> = popup
            .items
            .iter()
            .filter_map(|(_, item)| image_layer(item))
            .filter(|layer| self.images.insert(*layer))
            .collect();
        let diff = self.mirror.diff(frame.origin(), popup.items);
        if !diff.is_empty() {
            commands.push(RenderCommand::Scene(diff));
        }
        let mirror = &self.mirror;
        commands.extend(
            ledger
                .commands_for(&mut self.followed, |node| mirror.shows(node), motion)
                .into_iter()
                .map(RenderCommand::Motion),
        );
        self.link.push_commands(commands);
        missing
    }
}

#[derive(Default)]
pub(crate) struct Popups {
    pub(crate) surface: PopupSurface,
    frames: Vec<PopupFrame>,
    links: Vec<PopupLink>,
    withheld: Withheld,
    ledger: MotionLedger,
}

impl Popups {
    pub(crate) fn set_cursor(&self, cursor: CursorIcon) {
        self.links
            .iter()
            .for_each(|popup| popup.native.set_cursor(cursor));
    }

    pub(crate) fn external(&mut self, update: &ExternalUpdate) {
        for popup in &mut self.links {
            match update {
                ExternalUpdate::Image { layer, .. } | ExternalUpdate::Monochrome { layer, .. } => {
                    if !popup.images.contains(layer) {
                        continue;
                    }
                }
                ExternalUpdate::Release { layer } => {
                    if !popup.images.remove(layer) {
                        continue;
                    }
                }
                ExternalUpdate::Clear(_) | ExternalUpdate::Transition(_) => continue,
                ExternalUpdate::ReducedMotion(_) => {}
                #[cfg(windows)]
                ExternalUpdate::MonitorChanged => {}
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                ExternalUpdate::DesktopText(_) => {}
            }
            popup.link.external(update.clone());
        }
    }

    fn submit(
        &mut self,
        detached: Vec<DetachedPopup>,
        commands: Vec<RenderCommand>,
        scale: f32,
        restore: impl Fn(aqua_core::NodeId) -> Option<DisplayItem>,
    ) -> (Vec<RenderCommand>, Vec<u64>) {
        let mut motion = Vec::new();
        for command in &commands {
            if let RenderCommand::Motion(command) = command {
                self.ledger.observe(command);
                if !self.links.is_empty() {
                    motion.push(*command);
                }
            }
        }
        if detached.is_empty() && self.frames.is_empty() {
            return (commands, Vec::new());
        }
        self.frames = detached
            .iter()
            .map(|popup| PopupFrame {
                overlay: popup.overlay,
                frame: snapped(popup.ink, scale),
            })
            .collect();
        let mut missing = Vec::new();
        let mut withheld = HashSet::new();
        for popup in detached {
            let Some(link) = self
                .links
                .iter_mut()
                .find(|link| link.overlay == popup.overlay)
            else {
                continue;
            };
            if link.stage == Stage::Presented {
                withheld.extend(popup.items.iter().map(|(node, _)| *node));
            }
            missing.extend(link.follow(popup, scale, &self.ledger, &motion));
        }
        (self.withheld.filter(withheld, commands, restore), missing)
    }
}

impl Aqua {
    pub(crate) fn set_popup_surface(
        &mut self,
        app: &mut impl Application,
        owner: AquaWindowId,
        surface: PopupSurface,
    ) {
        if let Some(record) = self.windows.get_mut(&owner) {
            record.popups.surface = surface;
            let logical = match surface {
                PopupSurface::Native { screen } => {
                    let start = record.zoom.inward_point(screen.origin());
                    let end = record
                        .zoom
                        .inward_point(aqua_core::Point::new(screen.right(), screen.bottom()));
                    PopupSurface::Native {
                        screen: Rect::from_edges(start.x, start.y, end.x, end.y),
                    }
                }
                PopupSurface::InWindow | PopupSurface::Clamped | PopupSurface::Compositor => {
                    surface
                }
            };
            if app.set_popup_surface(owner, logical) {
                self.scheduler.request_frame(owner, FrameReason::EXPLICIT);
            }
        }
    }

    pub(crate) fn clamp_popups(&mut self, app: &mut impl Application, owner: AquaWindowId) {
        self.set_popup_surface(app, owner, PopupSurface::Clamped);
        self.submit(app, owner, Vec::new());
    }

    pub(crate) fn submit(
        &mut self,
        app: &mut impl Application,
        id: AquaWindowId,
        commands: Vec<RenderCommand>,
    ) {
        let detached = app.detached_popups(id);
        let Some(record) = self.windows.get_mut(&id) else {
            return;
        };
        let Some(link) = record.link.as_mut() else {
            return;
        };
        let (commands, missing) = record.popups.submit(
            detached,
            commands,
            record.observed.scale_factor as f32,
            |node| app.scene_item(id, node),
        );
        if commands
            .iter()
            .any(|command| matches!(command, RenderCommand::Scene(_)))
        {
            #[cfg(feature = "tracy")]
            crate::profile::framed();
            self.scheduler.await_present(id);
        }
        link.push_commands(commands);
        if !missing.is_empty() {
            app.reload_images(id, &missing);
            self.scheduler.request_frame(id, FrameReason::EXPLICIT);
        }
    }

    pub(crate) fn native_of(&self, id: AquaWindowId) -> Option<Rc<dyn NativeWindow>> {
        match self.windows.get(&id) {
            Some(record) => record.native.clone(),
            None => self
                .windows
                .values()
                .flat_map(|record| &record.popups.links)
                .find(|popup| popup.window == id)
                .map(|popup| popup.native.clone()),
        }
    }

    pub(crate) fn popup_owner(&self, window: AquaWindowId) -> Option<AquaWindowId> {
        self.windows
            .iter()
            .find(|(_, record)| {
                record
                    .popups
                    .links
                    .iter()
                    .any(|popup| popup.window == window)
            })
            .map(|(id, _)| *id)
    }

    pub(crate) fn drain_popup(
        &mut self,
        app: &mut impl Application,
        owner: AquaWindowId,
        window: AquaWindowId,
    ) {
        let Some(popup) = self.windows.get_mut(&owner).and_then(|record| {
            record
                .popups
                .links
                .iter_mut()
                .find(|popup| popup.window == window)
        }) else {
            return;
        };
        let events = popup.link.poll();
        let first = popup.stage == Stage::AwaitingFrame
            && events
                .iter()
                .any(|event| matches!(event, RenderEvent::Presented(_)));
        if first {
            popup.stage = Stage::Presented;
            self.submit(app, owner, Vec::new());
        }
        let lost = events
            .iter()
            .any(|event| matches!(event, RenderEvent::DeviceLost));
        for event in events {
            if let RenderEvent::Diagnostic(_) = event {
                app.step_input(owner, RuntimeInput::Render(event));
            }
        }
        if lost {
            self.render_errors += 1;
            self.with_ctx(|ctx| app.on_render_error(ctx, owner, "popup device lost"));
            self.clamp_popups(app, owner);
        }
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
impl Aqua {
    pub(crate) fn popup_frames(&self, owner: AquaWindowId) -> &[PopupFrame] {
        self.windows
            .get(&owner)
            .map_or(&[], |record| record.popups.frames.as_slice())
    }

    pub(crate) fn attach_popup(
        &mut self,
        app: &mut impl Application,
        owner: AquaWindowId,
        overlay: OverlayId,
        (window, native): (AquaWindowId, Rc<dyn NativeWindow>),
        (factory, interval): (InitFactory, Duration),
    ) -> bool {
        let Some(link) = self.spawn_link(window, factory, interval) else {
            return false;
        };
        let Some(record) = self.windows.get_mut(&owner) else {
            return false;
        };
        link.set_immediate(!record.vsync);
        record.popups.links.push(PopupLink {
            overlay,
            window,
            native,
            link,
            stage: Stage::AwaitingFrame,
            viewport: None,
            mirror: Mirror::default(),
            followed: HashSet::new(),
            images: HashSet::new(),
        });
        self.submit(app, owner, Vec::new());
        true
    }

    pub(crate) fn detach_popup(&mut self, app: &mut impl Application, window: AquaWindowId) {
        let Some(owner) = self.popup_owner(window) else {
            return;
        };
        if let Some(record) = self.windows.get_mut(&owner) {
            record.popups.links.retain(|popup| popup.window != window);
        }
        self.submit(app, owner, Vec::new());
    }
}
