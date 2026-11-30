#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
use aqua::prelude::*;
use aqua::Application;
use aqua::UiApp;
use aqua_reactive::ReadSignal;

struct KeyboardProbe {
    ui: UiApp,
    text: ReadSignal<String>,
    checked_first: bool,
}

impl Application for KeyboardProbe {
    fn on_window_event(&mut self, ctx: &mut AppCtx, id: AquaWindowId, event: &WindowEvent) {
        self.ui.on_window_event(ctx, id, event);
    }
    fn on_input(&mut self, ctx: &mut AppCtx, id: AquaWindowId, event: &InputEvent) {
        self.ui.on_input(ctx, id, event);
        if matches!(
            event,
            InputEvent::KeyDown(KeyEvent {
                key: Key::Named(NamedKey::Function(11)),
                ..
            })
        ) {
            self.ui.sync().unwrap();
            assert_eq!(
                self.text.get(),
                "AB",
                "one native Backspace deletes c exactly once and inserts no control text"
            );
            self.checked_first = true;
        }
        if matches!(
            event,
            InputEvent::KeyDown(KeyEvent {
                key: Key::Named(NamedKey::Function(12)),
                ..
            })
        ) {
            self.ui.sync().unwrap();
            assert!(
                self.checked_first,
                "intermediate native Backspace assertion must run"
            );
            assert_eq!(
                self.text.get(),
                "",
                "native Backspace must remove characters without reinserting controls"
            );
            println!(
                "WINDOWS_INPUT_OK: native Backspace, Delete, Tab and Enter leave no control characters"
            );
            ctx.quit();
        }
    }
    fn build_scene(&mut self, window: &ObservedWindowState, now: Instant) -> Option<Instant> {
        self.ui.build_scene(window, now)
    }
    fn scene_mut(&mut self, id: AquaWindowId) -> Option<&mut Scene> {
        Application::scene_mut(&mut self.ui, id)
    }
    fn reactive_runtime(&self) -> Option<&ReactiveRuntime> {
        self.ui.reactive_runtime()
    }
    fn step_input(&mut self, id: AquaWindowId, input: RuntimeInput) {
        self.ui.step_input(id, input);
    }
    fn take_output(&mut self, id: AquaWindowId) -> RuntimeOutput {
        self.ui.take_output(id)
    }
    fn on_a11y_action(
        &mut self,
        ctx: &mut AppCtx,
        id: AquaWindowId,
        request: &aqua_protocol::A11yActionRequest,
    ) {
        self.ui.on_a11y_action(ctx, id, request);
    }
    fn input_invalidation_epoch(&self, id: AquaWindowId) -> u64 {
        self.ui.input_invalidation_epoch(id)
    }
}

fn main() -> Result<(), String> {
    let mut config = AquaConfig::default();
    config.window.title = "Aqua native keyboard regression".into();
    config.window.inner_size = aqua_protocol::geometry::LogicalSize::new(400.0, 160.0);
    let aqua = Aqua::new(config)?;
    let mut app = UiApp::new(aqua.fonts().clone(), aqua.runs().clone());
    let (read, write) = app.scope().signal("AB".to_owned());
    app.mount(|_| {
        aqua::ui::Container::new()
            .padding(16)
            .width(aqua::px(360.0))
            .child(
                aqua::ui::Text::builder()
                    .bind((read.clone(), write))
                    .width(aqua::px(320.0))
                    .height(aqua::px(48.0))
                    .build(),
            )
            .build()
    })
    .map_err(|e| e.to_string())?;
    let field = app.tree().traverse().into_iter().find(|id| matches!(&app.tree().get(*id).unwrap().kind, aqua_ui::NodeKind::Text(t) if t.is_editable())).unwrap();
    app.tree_mut().set_focused(Some(field));
    aqua.run(KeyboardProbe {
        ui: app,
        text: read,
        checked_first: false,
    })
}
