//! Root application builder: the canonical Aqua entry point.
//!
//! ```rust,no_run
//! # use aqua::{App, Config, Window, Appearance, Material, px};
//! # fn todo_app(cx: &aqua::Context) -> impl aqua::IntoView + use<> {
//! #     aqua::ui::Text::new("tasks").build()
//! # }
//! # fn main() -> Result<(), aqua::Error> {
//! App::new()
//!     .config(
//!         Config::default().window(
//!             Window::new()
//!                 .title("Aqua — Tasks")
//!                 .size(px(760.0), px(560.0))
//!                 .min_size(px(480.0), px(360.0))
//!                 .appearance(Appearance::Dark)
//!                 .material(Material::Glass),
//!         ),
//!     )
//!     .run_with_context(todo_app)?;
//! #     Ok(())
//! # }
//! ```
//!
//! `App` is pure until [`App::run`]: attaching a [`Config`] stores it, and
//! all OS/GPU work happens inside `run`. The authoring builders (`Config`,
//! `Window`, `Appearance`, `Material`) and the resolve seam (`ResolvedConfig`,
//! `ResolvedMaterial`, `ConfigError`) live in [`crate::config`] and are
//! consumed here through `Config::resolve(&OsPreferences) ->
//! Result<ResolvedConfig, ConfigError>` with `ResolvedConfig { runtime:
//! AquaConfig, material: ResolvedMaterial }`.

use crate::native::platform::shell::capability::query_preferences;
use aqua_protocol::prefs::SystemPrefs as OsPreferences;

use aqua_reactive::{DepTuple, Scope};
use aqua_ui::element::Element;

use crate::config::{Config, ResolvedConfig, ResolvedMaterial};
use crate::error::Error;
use crate::runtime::Aqua;
use crate::ui_app::{UiApp, UiAppError};

// ---------------------------------------------------------------------------
// Setup context + view vocabulary
// ---------------------------------------------------------------------------

pub struct Context<'a> {
    scope: &'a Scope,
    material: &'a ResolvedMaterial,
    images: &'a crate::images::ImageAssets,
}

impl<'a> Context<'a> {
    pub fn program(&self, build: impl FnOnce(&Scope) -> Element) -> Program {
        Program {
            root: build(self.scope),
        }
    }

    pub fn images(&self) -> crate::images::ImageAssets {
        self.images.clone()
    }
    /// Root reactive scope: create app signals here and pass them into
    /// [`Context::view`] as explicit dependencies.
    #[must_use]
    pub fn scope(&self) -> &Scope {
        self.scope
    }

    /// Startup material resolution for UI fallback styling
    /// (e.g. `if cx.material().is_glass() { ... }`): startup
    /// capability/policy snapshot, NOT proof the compositor applied
    /// anything (the window does not exist yet at setup time).
    #[must_use]
    pub fn material(&self) -> &ResolvedMaterial {
        self.material
    }

    #[deprecated(
        note = "mount a persistent program with Context::program; use bound properties, When and LiveList for updates"
    )]
    pub fn view<D, F>(&self, deps: D, render: F) -> ReactiveView<D, F>
    where
        D: DepTuple,
        F: FnMut(D::Values) -> Element + 'static,
    {
        ReactiveView { deps, render }
    }
}

/// Explicit-dependency view built by [`Context::view`]: the declared
/// dependency tuple plus the structural render closure.
pub struct ReactiveView<D, F> {
    deps: D,
    render: F,
}

pub struct Program {
    root: Element,
}

mod sealed {
    pub trait Sealed {}
    impl Sealed for aqua_ui::element::Element {}
    impl Sealed for super::Program {}
    impl<
            D: aqua_reactive::DepTuple,
            F: FnMut(D::Values) -> aqua_ui::element::Element + 'static,
        > Sealed for super::ReactiveView<D, F>
    {
    }
}

pub trait IntoView: sealed::Sealed {
    fn mount_into(self, ui: &mut UiApp) -> Result<(), UiAppError>;
}

impl IntoView for Program {
    fn mount_into(self, ui: &mut UiApp) -> Result<(), UiAppError> {
        ui.mount(|_| self.root)
    }
}

impl IntoView for Element {
    fn mount_into(self, ui: &mut UiApp) -> Result<(), UiAppError> {
        ui.mount(|_| self)
    }
}

impl<D, F> IntoView for ReactiveView<D, F>
where
    D: DepTuple,
    F: FnMut(D::Values) -> Element + 'static,
{
    fn mount_into(self, ui: &mut UiApp) -> Result<(), UiAppError> {
        ui.mount_reactive(self.deps, self.render)
    }
}

// ---------------------------------------------------------------------------
// Root builder
// ---------------------------------------------------------------------------

/// Canonical application builder. Pure until [`App::run`].
#[derive(Debug, Clone, Default)]
pub struct App {
    config: Option<Config>,
}

impl App {
    /// Empty builder (default config unless [`App::config`] overrides).
    #[must_use]
    pub fn new() -> Self {
        Self { config: None }
    }

    /// Attach the authoring config. Pure: stored, not resolved.
    #[must_use]
    pub fn config(mut self, config: Config) -> Self {
        self.config = Some(config);
        self
    }

    /// Resolve, mount, and run: exactly one OS-preferences snapshot feeds
    /// both [`Config::resolve`] and runtime construction
    /// (`Aqua::new_with_preferences`, crate-private), so startup never
    /// snapshots the OS twice. Legacy [`Aqua::new`] keeps querying itself
    /// for direct low-level use.
    ///
    /// Pipeline (shared with the headless tests through [`App::prepare`]):
    /// resolve → construct → reduced-motion policy + shared fonts/runs →
    /// setup factory → mount → GUI loop, or — when the resolved config is
    /// headless — the canonical headless one-frame lifecycle (mount →
    /// flush/layout/scene → dispose) instead of the loop. Invalid config
    /// never executes the factory. Any setup panic becomes [`Error::Init`]
    /// after disposing the host; any mount failure becomes [`Error::Mount`]
    /// after disposing the host.
    #[cfg(feature = "host")]
    pub fn run_with_context<V: IntoView>(
        self,
        setup: impl FnOnce(&Context) -> V,
    ) -> Result<(), Error> {
        self.run_view(setup)
    }

    fn run_view<V>(self, setup: impl FnOnce(&Context) -> V) -> Result<(), Error>
    where
        V: IntoView,
    {
        let prefs = query_preferences();
        Self::prepare(self.config.unwrap_or_default(), &prefs, setup)?.run()
    }

    #[cfg(feature = "host")]
    pub fn into_runtime(self) -> Result<Aqua, Error> {
        let prefs = query_preferences();
        let resolved = self
            .config
            .unwrap_or_default()
            .resolve(&prefs)
            .map_err(Error::Config)?;
        Aqua::new_with_preferences(resolved.runtime, prefs).map_err(Error::Init)
    }

    pub fn with_theme<T: crate::AppTheme>(self, theme: T) -> ThemedApp<T> {
        ThemedApp { app: self, theme }
    }

    pub fn run<E>(self, setup: impl FnOnce(&crate::Scope) -> E) -> Result<(), Error>
    where
        E: Into<Element>,
    {
        self.run_view(|cx| cx.program(|scope| setup(&crate::Scope(scope.clone())).into()))
    }

    /// The exact preparation [`App::run`] executes: resolve → construct →
    /// motion policy → setup → mount. Internal tests drive this same
    /// function headless — there is no parallel fake pipeline.
    pub(crate) fn prepare<V>(
        config: Config,
        prefs: &OsPreferences,
        setup: impl FnOnce(&Context) -> V,
    ) -> Result<Prepared, Error>
    where
        V: IntoView,
    {
        let resolved = config.resolve(prefs).map_err(Error::Config)?;
        let aqua = Aqua::new_with_preferences(resolved.runtime.clone(), prefs.clone())
            .map_err(Error::Init)?;
        let mut ui = UiApp::new(aqua.fonts().clone(), aqua.runs().clone());
        ui.set_motion_policy(prefs.reduce_motion.is_on() || resolved.runtime.reduced_motion);
        ui.set_text_scale(prefs.text_scale.factor());
        ui.set_appearance(resolved.runtime.window.theme, prefs.theme);
        crate::services::install(ui.scope(), &resolved, prefs);
        let images = crate::images::ImageAssets::default();
        images.set_fonts(aqua.fonts().clone());
        ui.scope().provide(ui.scope().stored(images.clone()));
        ui.scope().provide(ui.scope().stored(aqua.fonts().clone()));
        let view = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let ctx = Context {
                scope: ui.scope(),
                material: &resolved.material,
                images: &images,
            };
            setup(&ctx)
        })) {
            Ok(view) => view,
            Err(payload) => {
                ui.dispose();
                return Err(Error::Init(panic_message(&payload)));
            }
        };
        if let Err(e) = view.mount_into(&mut ui) {
            ui.dispose();
            return Err(Error::Mount(e));
        }
        Ok(Prepared {
            aqua,
            ui,
            resolved,
            images,
        })
    }
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
impl App {
    pub async fn run_in_browser<E>(
        self,
        canvas: web_sys::HtmlCanvasElement,
        setup: impl FnOnce(&crate::Scope) -> E,
    ) -> Result<crate::web::BrowserApp<crate::images::ManagedUiApp>, wasm_bindgen::JsValue>
    where
        E: Into<Element>,
    {
        let surface = crate::web::prepare(canvas).await?;
        let prefs = query_preferences();
        let Prepared {
            aqua,
            ui,
            resolved,
            images,
        } = Self::prepare(self.config.unwrap_or_default(), &prefs, |cx| {
            cx.program(|scope| setup(&crate::Scope(scope.clone())).into())
        })
        .map_err(|error| wasm_bindgen::JsValue::from_str(&error.to_string()))?;
        surface.run(
            aqua,
            crate::images::ManagedUiApp::new(ui, images),
            resolved.runtime.window.title.clone(),
        )
    }
}

pub struct ThemedApp<T> {
    app: App,
    theme: T,
}

impl<T: crate::AppTheme> ThemedApp<T> {
    pub fn config(mut self, config: Config) -> Self {
        self.app = self.app.config(config);
        self
    }

    pub fn run<E: Into<Element>>(
        self,
        setup: impl FnOnce(&crate::Scope) -> E,
    ) -> Result<(), Error> {
        let config = self
            .app
            .config
            .unwrap_or_default()
            .appearance(self.theme.appearance());
        App::new().config(config).run(|scope| {
            let handle = crate::provide_theme(scope, self.theme);
            let chrome = scope.derive1(&handle.signal(), |theme| theme.appearance());
            scope.provide(ChromeAppearance(chrome));
            setup(scope)
        })
    }
}

#[derive(Clone, Copy)]
pub(crate) struct ChromeAppearance(pub aqua_reactive::ReadSignal<crate::Appearance>);

/// Resolved + mounted application, ready to enter the GUI loop or the
/// headless one-frame lifecycle. Built only by [`App::prepare`].
pub(crate) struct Prepared {
    aqua: Aqua,
    ui: UiApp,
    resolved: ResolvedConfig,
    images: crate::images::ImageAssets,
}

impl Prepared {
    fn run(self) -> Result<(), Error> {
        let Prepared {
            aqua,
            mut ui,
            resolved,
            images,
        } = self;
        if resolved.runtime.headless {
            return run_headless_one_frame(&mut ui, &resolved);
        }
        aqua.run(crate::images::ManagedUiApp::new(ui, images))
            .map_err(Error::Runtime)?;
        Ok(())
    }
}

fn run_headless_one_frame(ui: &mut UiApp, resolved: &ResolvedConfig) -> Result<(), Error> {
    let size = resolved.runtime.window.inner_size.as_core_size();
    ui.set_viewport(size.w, size.h, 1.0);
    let result = ui.build_frame().map(|_| ()).map_err(Error::Mount);
    ui.dispose();
    result
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "setup factory panicked".to_string()
    }
}

// ---------------------------------------------------------------------------
// Internal tests (same prepare pipeline as run, headless)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use aqua_protocol::prefs::PrefState;
    use aqua_protocol::WindowMaterial;
    use aqua_reactive::{ReadSignal, WriteSignal};
    use aqua_ui::element::ui::{Container, Text as UiText};
    use aqua_ui::style::{pct, px, Style};
    use aqua_ui::tree::NodeKind;

    use crate::config::{Material, Theme, Window};

    fn test_window() -> Window {
        Window::new()
            .title("app-test")
            .size(px(760.0), px(560.0))
            .min_size(px(480.0), px(360.0))
            .theme(Theme::Dark)
            .material(Material::Glass)
    }

    fn hello_box(label: &str) -> Element {
        Container::new()
            .style(Style::new().width(px(200.0)).height(px(100.0)))
            .child(
                UiText::builder()
                    .arg(label)
                    .style(Style::new().width(px(120.0)).height(px(40.0)))
                    .build(),
            )
            .build()
    }

    fn texts(ui: &UiApp) -> Vec<String> {
        ui.tree()
            .traverse()
            .into_iter()
            .filter_map(|n| match ui.tree().get(n).map(|r| &r.kind) {
                Some(NodeKind::Text(t)) if !t.is_editable() && !t.text().is_empty() => {
                    Some(t.text().to_string())
                }
                _ => None,
            })
            .collect()
    }

    fn build_window_frame(ui: &mut UiApp, resolved: &ResolvedConfig) -> Result<(), UiAppError> {
        let size = resolved.runtime.window.inner_size;
        ui.set_viewport(size.width as f32, size.height as f32, 1.0);
        ui.build_frame().map(|_| ())
    }

    #[test]
    fn builders_are_pure_until_run() {
        // Storing invalid values must not panic; nothing runs without run().
        let _app = App::new().config(
            Config::default()
                .fps(0)
                .window(Window::new().size(px(0.0), px(-3.0))),
        );
    }

    #[test]
    fn static_element_mounts_and_builds_one_frame() {
        let prefs = OsPreferences::fallback();
        let mut prepared = App::prepare(Config::default().window(test_window()), &prefs, |_cx| {
            hello_box("hello")
        })
        .expect("valid config prepares");
        assert_eq!(prepared.resolved.material.requested(), Material::Glass);
        assert!(!prepared.resolved.material.reason().is_empty());
        build_window_frame(&mut prepared.ui, &prepared.resolved).expect("one frame builds");
        assert!(
            prepared.ui.scene().ordered().count() > 0,
            "static content emits scene ops"
        );
        assert_eq!(prepared.ui.build_error(), None);
        assert!(texts(&prepared.ui).iter().any(|t| t == "hello"));
        prepared.ui.dispose();
        assert_eq!(prepared.ui.text_run_count(), 0);
    }

    #[test]
    #[expect(deprecated)]
    fn reactive_view_mounts_and_updates_on_explicit_deps() {
        let prefs = OsPreferences::fallback();
        let slot: Rc<RefCell<Option<WriteSignal<bool>>>> = Rc::new(RefCell::new(None));
        let slot_setup = Rc::clone(&slot);
        let mut prepared =
            App::prepare(Config::default().window(test_window()), &prefs, move |cx| {
                let (flag_r, flag_w): (ReadSignal<bool>, WriteSignal<bool>) =
                    cx.scope().signal(false);
                *slot_setup.borrow_mut() = Some(flag_w);
                cx.view((flag_r,), move |(flag,)| {
                    hello_box(if flag { "flag-on" } else { "flag-off" })
                })
            })
            .expect("reactive config prepares");
        build_window_frame(&mut prepared.ui, &prepared.resolved).expect("initial frame builds");
        assert!(texts(&prepared.ui).iter().any(|t| t == "flag-off"));
        slot.borrow()
            .as_ref()
            .expect("setup stashed the writer")
            .set(true);
        prepared
            .ui
            .sync()
            .expect("sync drains the structural render");
        build_window_frame(&mut prepared.ui, &prepared.resolved).expect("updated frame builds");
        let labels = texts(&prepared.ui);
        assert!(
            labels.iter().any(|t| t == "flag-on"),
            "dep change rerenders: {labels:?}"
        );
        assert!(!labels.iter().any(|t| t == "flag-off"));
        assert_eq!(prepared.ui.build_error(), None);
        prepared.ui.dispose();
    }

    #[test]
    fn resolved_material_reaches_setup_for_ui_branching() {
        let mut prefs = OsPreferences::fallback();
        prefs.high_contrast = PrefState::On;
        let mut prepared = App::prepare(Config::default().window(test_window()), &prefs, |cx| {
            hello_box(if cx.material().is_glass() {
                "glass-ui"
            } else {
                "solid-ui"
            })
        })
        .expect("config prepares under opaque prefs");
        assert_eq!(prepared.resolved.material.requested(), Material::Glass);
        assert_eq!(prepared.resolved.material.resolved(), WindowMaterial::Solid);
        assert!(!prepared.resolved.material.is_glass());
        build_window_frame(&mut prepared.ui, &prepared.resolved).expect("frame builds");
        assert!(texts(&prepared.ui).iter().any(|t| t == "solid-ui"));
        prepared.ui.dispose();
    }

    #[test]
    fn authoring_reduced_motion_snaps_tweens_with_os_prefs_off() {
        use aqua_ui::motion::{Easing, MotionKind, MotionValue, ReducedMotion};
        // OS reports no reduced-motion preference here.
        let prefs = OsPreferences::fallback();
        assert!(!prefs.reduce_motion.is_on());
        let tween = || MotionKind::Tween {
            duration_secs: 1.0,
            easing: Easing::Linear,
        };
        // Authoring request on: the host controller is in Reduce mode and a
        // real 1s tween snaps to its target on the first sample.
        let mut reduced = App::prepare(
            Config::default().reduced_motion(true).window(test_window()),
            &prefs,
            |_cx| hello_box("motion"),
        )
        .expect("config prepares");
        assert_eq!(
            reduced.ui.host().motion().reduced_motion(),
            ReducedMotion::Reduce
        );
        let motion = reduced.ui.host_mut().motion_mut();
        let h = motion.spawn(None, MotionValue::Scalar(0.0), tween(), 0.0);
        motion
            .set_target(h, MotionValue::Scalar(100.0), 0.0)
            .expect("live handle retargets");
        motion.advance(0.0);
        assert!(motion.is_settled(h), "tween snaps under Reduce");
        assert_eq!(motion.peek(h), Some(MotionValue::Scalar(100.0)));
        // Control: no request, OS off — full motion, tween still in flight.
        let mut full = App::prepare(Config::default().window(test_window()), &prefs, |_cx| {
            hello_box("motion")
        })
        .expect("config prepares");
        assert_eq!(
            full.ui.host().motion().reduced_motion(),
            ReducedMotion::Full
        );
        let motion = full.ui.host_mut().motion_mut();
        let h = motion.spawn(None, MotionValue::Scalar(0.0), tween(), 0.0);
        motion
            .set_target(h, MotionValue::Scalar(100.0), 0.0)
            .expect("live handle retargets");
        motion.advance(0.0);
        assert!(!motion.is_settled(h), "tween animates under Full");
        assert_eq!(motion.peek(h), Some(MotionValue::Scalar(0.0)));
        reduced.ui.dispose();
        full.ui.dispose();
    }

    #[test]
    #[expect(deprecated)]
    fn dispose_runs_scope_cleanups_and_releases_text_runs() {
        let prefs = OsPreferences::fallback();
        let cleanups = Rc::new(Cell::new(0u32));
        let cleanups_setup = Rc::clone(&cleanups);
        let mut prepared =
            App::prepare(Config::default().window(test_window()), &prefs, move |cx| {
                let cleanups = Rc::clone(&cleanups_setup);
                cx.scope().on_cleanup(move || {
                    cleanups.set(cleanups.get() + 1);
                });
                cx.view((cx.scope().signal(0u32).0,), move |_| hello_box("bye"))
            })
            .expect("config prepares");
        build_window_frame(&mut prepared.ui, &prepared.resolved)
            .expect("frame builds and mints runs");
        assert!(
            prepared.ui.text_run_count() > 0,
            "shaped text is retained before dispose"
        );
        prepared.ui.dispose();
        assert_eq!(cleanups.get(), 1, "root scope cleanup ran exactly once");
        assert_eq!(prepared.ui.text_run_count(), 0, "runs left the host");
        prepared.ui.dispose();
        assert_eq!(cleanups.get(), 1, "repeat dispose is a no-op");
    }

    #[test]
    fn invalid_config_rejects_before_setup_runs() {
        let prefs = OsPreferences::fallback();
        for config in [
            Config::default().window(Window::new().size(px(0.0), px(560.0))),
            Config::default().window(Window::new().size(px(760.0), px(f32::NAN))),
            Config::default().window(
                Window::new()
                    .size(px(100.0), px(100.0))
                    .min_size(px(200.0), px(50.0)),
            ),
            Config::default().fps(0),
            Config::default().window(Window::new().size(pct(50.0), px(560.0))),
        ] {
            let ran = Rc::new(Cell::new(false));
            let ran_setup = Rc::clone(&ran);
            let result = App::prepare(config, &prefs, move |_cx| {
                ran_setup.set(true);
                hello_box("must not mount")
            });
            assert!(
                matches!(result, Err(Error::Config(_))),
                "invalid config maps to Error::Config"
            );
            assert!(!ran.get(), "setup factory never executes on invalid config");
        }
    }

    #[test]
    fn setup_panic_disposes_host_and_maps_to_init() {
        let prefs = OsPreferences::fallback();
        let cleanups = Rc::new(Cell::new(0u32));
        let cleanups_setup = Rc::clone(&cleanups);
        let result: Result<Prepared, Error> = App::prepare(
            Config::default().window(test_window()),
            &prefs,
            move |cx| -> Element {
                let cleanups = Rc::clone(&cleanups_setup);
                cx.scope().on_cleanup(move || {
                    cleanups.set(cleanups.get() + 1);
                });
                panic!("boom in setup");
            },
        );
        assert!(
            matches!(result, Err(Error::Init(_))),
            "setup panic maps to Error::Init"
        );
        assert_eq!(cleanups.get(), 1, "host disposed on setup failure");
    }

    #[test]
    fn headless_run_builds_one_frame_black_box() {
        // True black-box `.run(...)`: no window, no GPU, Ok on success.
        App::new()
            .config(Config::default().headless(true).window(test_window()))
            .run(|_cx| hello_box("headless"))
            .expect("headless one-frame run succeeds");
    }

    #[test]
    fn headless_run_rejects_invalid_config_without_running_setup() {
        let ran = Rc::new(Cell::new(false));
        let ran_setup = Rc::clone(&ran);
        let result = App::new()
            .config(
                Config::default()
                    .headless(true)
                    .window(Window::new().size(px(0.0), px(0.0))),
            )
            .run(move |_cx| {
                ran_setup.set(true);
                hello_box("must not mount")
            });
        assert!(matches!(result, Err(Error::Config(_))));
        assert!(!ran.get());
    }

    #[test]
    fn desktop_failures_reach_the_platform_signal_even_when_they_repeat() {
        use crate::desktop::{DesktopFailure, DesktopRequest};
        use crate::runtime::Application;
        use aqua_protocol::window::{WindowError, WindowRequest};

        let mut prepared = App::prepare(
            Config::default().window(test_window()),
            &OsPreferences::fallback(),
            |_| hello_box("failures"),
        )
        .expect("prepare succeeds");
        let failure = prepared
            .ui
            .scope()
            .context::<crate::services::Platform>()
            .expect("platform service installed")
            .failure();
        let id = prepared.aqua.alloc_id();
        let mut managed = crate::images::ManagedUiApp::new(prepared.ui, prepared.images);
        assert_eq!(failure.get(), None);

        let request = DesktopRequest::Open {
            target: "https://example.com".into(),
        };
        managed.on_desktop_failure(&DesktopFailure::new(request.clone(), "no browser"));
        let first = failure.get().expect("the failure is published");
        assert_eq!(
            (&first.request, first.reason.as_str()),
            (&request, "no browser")
        );
        managed.on_desktop_failure(&DesktopFailure::new(request, "no browser"));
        assert_ne!(
            failure.get(),
            Some(first),
            "the same failure twice is two failures"
        );

        managed.on_window_request_error(
            &WindowRequest::SetBadge(id, None),
            &WindowError::Native("no session bus".into()),
        );
        assert_eq!(
            failure.get().map(|failure| failure.request),
            Some(DesktopRequest::Badge)
        );
    }

    #[test]
    fn preferences_changed_updates_signals_text_scale_and_motion_policy() {
        use aqua_protocol::prefs::{PreferenceSource, TextScale};
        use aqua_protocol::{ColorScheme, LogicalSize, ObservedWindowState, WindowEvent};
        use aqua_ui::motion::ReducedMotion;

        let initial = OsPreferences::fallback();
        let mut prepared = App::prepare(Config::default().window(test_window()), &initial, |cx| {
            let prefs = cx
                .scope()
                .context::<crate::services::Platform>()
                .expect("platform service installed")
                .preferences();
            assert!(!prefs.high_contrast().get());
            assert!(!prefs.forced_colors().get());
            assert_eq!(prefs.accent().get(), aqua_core::Reading::NotReported);
            assert!(!prefs.reduce_motion().get());
            assert_eq!(prefs.text_scale().get(), TextScale::NORMAL);
            hello_box("prefs-live")
        })
        .expect("prepare succeeds");

        let prefs_handle = prepared
            .ui
            .scope()
            .context::<crate::services::Platform>()
            .expect("platform service installed")
            .preferences();
        let id = prepared.aqua.alloc_id();
        prepared.aqua.add_headless_window(ObservedWindowState::new(
            id,
            "prefs-live".to_string(),
            LogicalSize::new(760.0, 560.0),
        ));
        let mut managed = crate::images::ManagedUiApp::new(prepared.ui, prepared.images);

        let accent = aqua_core::Srgba8::new(0, 120, 212, 255);
        let black = aqua_core::Srgba8::new(0, 0, 0, 255);
        let white = aqua_core::Srgba8::new(255, 255, 255, 255);
        let palette = aqua_protocol::prefs::SystemColors {
            canvas: black,
            canvas_text: white,
            link_text: aqua_core::Srgba8::new(255, 255, 0, 255),
            gray_text: aqua_core::Srgba8::new(63, 242, 63, 255),
            highlight: aqua_core::Srgba8::new(26, 235, 255, 255),
            highlight_text: black,
            button_face: black,
            button_text: white,
        };
        let updated = OsPreferences {
            reduce_motion: PrefState::On,
            reduce_transparency: PrefState::Off,
            high_contrast: PrefState::On,
            forced_colors: aqua_protocol::prefs::ForcedColors::On {
                theme: aqua_core::Reading::Reported("High Contrast Black".into()),
                palette: aqua_core::Reading::Reported(palette),
            },
            accent: aqua_core::Reading::Reported(accent),
            text_scale: TextScale::from_percent(200),
            theme: ColorScheme::Dark,
            source: PreferenceSource::Browser,
        };
        prepared.aqua.dispatch_window_event(
            &mut managed,
            id,
            &WindowEvent::PreferencesChanged(id, updated.clone()),
        );

        assert_eq!(prepared.aqua.preferences(), &updated);
        assert!(prepared.aqua.motion_reduced());
        assert!(prefs_handle.high_contrast().get());
        assert!(prefs_handle.forced_colors().get());
        assert_eq!(
            prefs_handle.forced_palette().get(),
            aqua_core::Reading::Reported(palette)
        );
        assert_eq!(
            prefs_handle.accent().get(),
            aqua_core::Reading::Reported(accent)
        );
        assert!(prefs_handle.reduce_motion().get());
        assert_eq!(prefs_handle.text_scale().get().percent(), 200);
        assert_eq!(prefs_handle.appearance().get(), crate::Appearance::Dark);
        assert_eq!(managed.ui().text_scale(), 2.0);
        assert_eq!(
            managed.ui().host().motion().reduced_motion(),
            ReducedMotion::Reduce
        );

        // Toggle reduced_motion back off
        let relaxed = OsPreferences {
            reduce_motion: PrefState::Off,
            ..updated
        };
        prepared.aqua.dispatch_window_event(
            &mut managed,
            id,
            &WindowEvent::PreferencesChanged(id, relaxed),
        );
        assert!(!prepared.aqua.motion_reduced());
        assert!(!prefs_handle.reduce_motion().get());
        assert_eq!(
            managed.ui().host().motion().reduced_motion(),
            ReducedMotion::Full
        );
    }
}
