use std::cell::{OnceCell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};

use aqua_a11y_atspi::{AtspiAdapter, Connection};
use aqua_core::{ClickSettings, CursorIcon, Rect};
use aqua_portal::taskbar::Launcher;
use aqua_protocol::chrome::DragRegions;
use aqua_protocol::monitor::DisplayInfo;
use aqua_protocol::window::WindowError;
use aqua_protocol::{
    A11yActionRequest, AccessTreeUpdate, BadgeError, TaskbarBadge, WindowId, WindowRequest,
};
use aqua_shell::AppId;
use aqua_shell_wayland::{TitleMask, TitleRaster, Unsupported, Window};
use aqua_text::raster::{place_glyph, GlyphImage, Rasterizer};
use aqua_text::{FontFamily, FontWeight, SharedFonts, TextLayout, TextStyle, WrapMode};
use aqua_transport::Inspector;

use super::platform::shell::failures::{self, Failure};
use super::platform::shell::prefs;
use crate::native_window::NativeWindow;
use crate::runtime::AccessSink;

type AskedBadge = (WindowId, Option<TaskbarBadge>);

pub struct Badge {
    app_id: Option<AppId>,
    launcher: OnceCell<Result<Launcher, BadgeError>>,
    latest: Arc<Mutex<Option<AskedBadge>>>,
}

impl Badge {
    pub fn new(app_id: Option<AppId>) -> Rc<Badge> {
        Rc::new(Badge {
            app_id,
            launcher: OnceCell::new(),
            latest: Arc::default(),
        })
    }

    fn set(&self, window: WindowId, badge: Option<TaskbarBadge>) -> Result<(), BadgeError> {
        if self.app_id.is_none() {
            return Err(BadgeError::Unsupported);
        }
        *self.latest.lock().unwrap_or_else(PoisonError::into_inner) = Some((window, badge));
        let latest = self.latest.clone();
        match self.launcher.get_or_init(|| {
            Launcher::new(self.app_id.clone()).map(|launcher| {
                let report = failures::reporter();
                launcher.on_failure(move |error| {
                    let asked = *latest.lock().unwrap_or_else(PoisonError::into_inner);
                    if let Some((window, badge)) = asked {
                        report(Failure::Badge {
                            window,
                            badge,
                            error,
                        });
                    }
                })
            })
        }) {
            Ok(launcher) => launcher.set_badge(badge),
            Err(error) => Err(error.clone()),
        }
    }
}

pub struct TitleText {
    fonts: SharedFonts,
    rasterizer: RefCell<Rasterizer>,
}

impl TitleText {
    pub fn new(fonts: SharedFonts) -> Rc<TitleText> {
        Rc::new(TitleText {
            fonts,
            rasterizer: RefCell::new(Rasterizer::new()),
        })
    }
}

fn coverage(image: &GlyphImage) -> (&aqua_text::raster::Bitmap, usize, usize) {
    match image {
        GlyphImage::Mask(bitmap) => (bitmap, 1, 0),
        GlyphImage::SubpixelRgb(bitmap) => (bitmap, 3, 1),
        GlyphImage::Color(bitmap) => (bitmap, 4, 3),
    }
}

impl TitleRaster for TitleText {
    fn raster(&self, title: &str, size_px: f32, max_width_px: u32) -> Option<TitleMask> {
        let style = TextStyle {
            families: vec![FontFamily::SansSerif],
            size_px,
            line_height_px: (size_px * 1.3).ceil(),
            weight: FontWeight(600),
            ..TextStyle::default()
        };
        let mut layout = TextLayout::new();
        layout.set_wrap(WrapMode::None);
        layout.set_text(title, &style);
        let mut fonts = self.fonts.lock();
        let laid = layout.layout(&mut fonts);
        let line = laid.lines.first().filter(|line| !line.glyphs.is_empty())?;
        let width = (line.width.ceil() as u32).clamp(1, max_width_px.max(1));
        let height = line.height.ceil().max(1.0) as u32;
        let mut alpha = vec![0u8; width as usize * height as usize];
        let mut rasterizer = self.rasterizer.borrow_mut();
        for glyph in &line.glyphs {
            let placement = place_glyph(glyph, 0.0, line.baseline_y - line.y_top, true);
            let Some(image) = rasterizer.rasterize(&mut fonts, &placement.key) else {
                continue;
            };
            let (bitmap, stride, channel) = coverage(&image);
            let left = i64::from(placement.x) + i64::from(bitmap.left);
            let top = i64::from(placement.y) - i64::from(bitmap.top);
            for row in 0..bitmap.height as i64 {
                for column in 0..bitmap.width as i64 {
                    let (x, y) = (left + column, top + row);
                    if x < 0 || y < 0 || x >= i64::from(width) || y >= i64::from(height) {
                        continue;
                    }
                    let source = bitmap.data
                        [((row * i64::from(bitmap.width) + column) as usize) * stride + channel];
                    let target = &mut alpha[(y * i64::from(width) + x) as usize];
                    *target = (*target).max(source);
                }
            }
        }
        Some(TitleMask {
            width,
            height,
            alpha,
        })
    }
}

pub struct WaylandWindow {
    pub window: Window,
    pub badge: Rc<Badge>,
}

fn rect_of((left, top, right, bottom): (i32, i32, i32, i32)) -> Rect {
    Rect {
        x: left as f32,
        y: top as f32,
        w: (right - left) as f32,
        h: (bottom - top) as f32,
    }
}

fn unsupported(reason: Unsupported) -> WindowError {
    WindowError::Unsupported(reason.reason())
}

fn report(operation: &str, result: Result<(), Unsupported>) {
    if let Err(error) = result {
        eprintln!("aqua: {operation}: {error}");
    }
}

impl NativeWindow for WaylandWindow {
    fn scale(&self) -> f64 {
        self.window.scale()
    }

    fn inner_size(&self) -> (u32, u32) {
        self.window.inner_size()
    }

    fn set_material(
        &self,
        material: aqua_protocol::WindowMaterial,
    ) -> aqua_protocol::WindowMaterial {
        self.window.set_material(material).active
    }
    fn set_title(&self, title: &str) {
        self.window.set_title(title);
    }

    fn set_dark(&self, dark: bool) {
        self.window.set_dark(dark);
    }

    fn set_logical_size(&self, width: f64, height: f64) {
        report("resize", self.window.set_logical_size(width, height));
    }

    fn set_min_logical_size(&self, size: Option<aqua_protocol::LogicalSize>) {
        self.window
            .set_min_logical_size(size.map(|size| (size.width, size.height)));
    }

    fn set_max_logical_size(
        &self,
        size: Option<aqua_protocol::LogicalSize>,
    ) -> Result<(), WindowError> {
        self.window
            .set_max_logical_size(size.map(|size| (size.width, size.height)));
        Ok(())
    }

    fn set_closable(&self, closable: bool) -> Result<(), WindowError> {
        self.window.set_closable(closable).map_err(unsupported)
    }

    fn set_fullscreen(&self, fullscreen: bool) -> Result<(), WindowError> {
        self.window.set_fullscreen(fullscreen).map_err(unsupported)
    }

    fn set_always_on_top(&self, on_top: bool) -> Result<(), WindowError> {
        self.window.set_topmost(on_top).map_err(unsupported)
    }

    fn set_visible(&self, visible: bool) {
        match visible {
            true => {
                if let Err(error) = self.window.show() {
                    eprintln!("aqua: show: {error}");
                }
            }
            false => self.window.hide(),
        }
    }

    fn set_minimized(&self, minimized: bool) {
        match minimized {
            true => report("minimize", self.window.minimize()),
            false => report("restore", self.window.restore_minimized()),
        }
    }

    fn set_maximized(&self, maximized: bool) {
        if self.window.is_maximized() != maximized {
            self.window.toggle_maximize();
        }
    }

    fn is_maximized(&self) -> bool {
        self.window.is_maximized()
    }

    fn activate(&self) {
        report("activate", self.window.activate());
    }

    fn set_outer_position(&self, x: i32, y: i32) {
        report("move", self.window.set_position(x, y));
    }

    fn center(&self) {
        report("center", Err(Unsupported::Position));
    }

    fn set_cursor(&self, cursor: CursorIcon) {
        self.window.set_cursor(cursor);
    }

    fn capture_keyboard(&self, capture: aqua_core::KeyboardCapture) {
        self.window.capture_keyboard(capture);
    }

    fn set_drag_regions(&self, regions: &DragRegions) {
        self.window.set_drag_regions(regions);
    }

    fn click_settings(&self) -> ClickSettings {
        prefs::click_settings()
    }

    fn display(&self) -> Option<DisplayInfo> {
        self.window.monitor().map(|monitor| DisplayInfo {
            name: Some(monitor.name),
            physical_bounds: rect_of(monitor.bounds),
            physical_work_area: rect_of(monitor.work_area),
            scale_factor: monitor.scale,
            refresh: monitor.refresh,
        })
    }

    fn set_badge(&self, badge: Option<TaskbarBadge>) -> Result<(), BadgeError> {
        self.badge.set(self.window.id(), badge)
    }

    fn destroy(&self) {
        self.window.destroy();
    }

    fn unsupported(&self, request: &WindowRequest) -> Option<&'static str> {
        let constrained = || self.window.is_maximized() || self.window.is_fullscreen();
        match request {
            WindowRequest::SetOuterPosition(..) | WindowRequest::Center(_) => {
                Some(Unsupported::Position.reason())
            }
            WindowRequest::SetMinimized(_, true) if !self.window.can_minimize() => {
                Some(Unsupported::Minimize.reason())
            }
            WindowRequest::SetMinimized(_, false) if !self.window.can_activate() => {
                Some(Unsupported::Unminimize.reason())
            }
            WindowRequest::SetMaximized(_, true) if !self.window.can_maximize() => {
                Some(Unsupported::Maximize.reason())
            }
            WindowRequest::Activate(_) if !self.window.can_activate() => {
                Some(Unsupported::Activation.reason())
            }
            WindowRequest::SetInnerSize(..) if constrained() => {
                Some(Unsupported::ConstrainedSize.reason())
            }
            _ => None,
        }
    }
}

pub struct AtspiSink {
    pub adapter: AtspiAdapter,
    pub window: Window,
    pub inspector: Option<Inspector>,
}

impl AccessSink for AtspiSink {
    fn needs_snapshot(&self) -> bool {
        self.inspector.is_some() || self.adapter.connection() == Connection::Connected
    }

    fn connection_epoch(&self) -> u64 {
        self.adapter.epoch()
    }

    fn missed_change(&mut self) {
        self.adapter.missed_change();
    }

    fn apply(&mut self, update: &AccessTreeUpdate) {
        let started = std::time::Instant::now();
        let _span = aqua_protocol::probe::span(aqua_protocol::probe::Phase::Build);
        if let Some(inspector) = &self.inspector {
            super::inspector::publish_tree(inspector, update);
        }
        self.adapter.set_window_name(&self.window.title());
        self.adapter.apply(update);
        crate::profile::note(|| {
            format!(
                "access_apply={}us nodes={}",
                started.elapsed().as_micros(),
                update.nodes.len()
            )
        });
    }

    fn drain_actions(&mut self) -> Vec<A11yActionRequest> {
        self.adapter.drain_actions()
    }

    fn window_focus(&mut self, focused: bool) {
        self.adapter.focus(focused);
    }

    fn window_title(&mut self, title: &str) {
        self.adapter.set_window_name(title);
    }
}
