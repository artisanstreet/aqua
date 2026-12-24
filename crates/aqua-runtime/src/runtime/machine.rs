use std::collections::{HashMap, HashSet};

use aqua_core::{
    ClipboardCommand, CursorIcon, InputEvent as CoreInputEvent, NodeId, Point, PointerButton, Rect,
    Size,
};
use aqua_protocol::{
    AccessAction, AccessTreeUpdate, DialogOutcome, DialogSpec, DragRegions, FileDropEvent, FrameId,
    FrameReason, FrameReport, GpuEvent, ImeCommand, ImeDocument, ImeEvent, ImeGeometry, ImeLine,
    ImeStop, ImeTraits, Instant, Machine, OsPreferences, RenderCommand, RenderEvent, RequestId,
    RuntimeInput, RuntimeOutput, ShellCommand, ShellEvent, Utf16Range, WindowId, WindowSpec,
};
use aqua_ui::input::{ClipboardPaste, ExternalFileDragEvent};
use aqua_ui::tree::{NodeKind, TextBacking};

use super::interaction::{PrimaryPaste, SelectionKey};
use super::Runtime;
use crate::emitter::emit_scene_diff;

#[derive(Clone, Copy, Debug, PartialEq)]
struct ImeProbe {
    node: NodeId,
    traits: ImeTraits,
    revision: u64,
    anchor: usize,
    caret: usize,
    composing: bool,
    area: Option<Rect>,
    layout: Option<LayoutKey>,
}

impl ImeProbe {
    fn same_field(self, previous: Self) -> bool {
        let secure = |traits: ImeTraits| traits.purpose == aqua_core::TextPurpose::Password;
        self.node == previous.node && secure(self.traits) == secure(previous.traits)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LayoutKey {
    run: aqua_text::RunId,
    revision: u64,
    scroll_bits: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum ImeState {
    #[default]
    Off,
    On(ImeProbe),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum CompositionEnd {
    #[default]
    Unreported,
    Reported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImeRequestError {
    NoTextInput,
    NoComposition,
    SecureInput,
}

impl std::fmt::Display for ImeRequestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImeRequestError::NoTextInput => {
                write!(f, "no focused text field holds the input method")
            }
            ImeRequestError::NoComposition => write!(f, "the focused text field is not composing"),
            ImeRequestError::SecureInput => write!(f, "password text cannot be reconverted"),
        }
    }
}

impl std::error::Error for ImeRequestError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AccessKey {
    epoch: u64,
    focus: NodeId,
    scale_bits: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum AccessState {
    #[default]
    Detached,
    Attached(Option<AccessKey>),
}

#[derive(Clone, Debug, Default)]
pub struct GpuState {
    pub lost: bool,
    pub presented: Option<FrameId>,
    pub report: Option<FrameReport>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum PrimaryButton {
    #[default]
    Up,
    Down,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum DragState {
    #[default]
    Idle,
    Hovering,
}

pub(super) struct Bridge {
    window: Option<WindowId>,
    next_window: u64,
    next_request: u64,
    visible: bool,
    pointer: Option<Point>,
    drag: DragState,
    cursor: Option<CursorIcon>,
    chrome_regions: Option<DragRegions>,
    regions: Option<DragRegions>,
    viewport: Option<(Size, f32)>,
    ime: ImeState,
    ime_area: Option<Rect>,
    ime_requests: Vec<ImeCommand>,
    composition_end: CompositionEnd,
    access: AccessState,
    pastes: HashSet<RequestId>,
    primary_pastes: HashMap<RequestId, PrimaryPaste>,
    primary_button: PrimaryButton,
    published_selection: Option<SelectionKey>,
    pub(super) input_consumed: bool,
    dialogs: Vec<(RequestId, DialogOutcome)>,
    queued: Vec<ShellCommand>,
    wake: Option<Instant>,
    preferences: OsPreferences,
    gpu: GpuState,
    render_events: Vec<RenderEvent>,
}

impl Bridge {
    pub(super) fn new() -> Self {
        Self {
            window: None,
            next_window: 1,
            next_request: 1,
            visible: true,
            pointer: None,
            drag: DragState::Idle,
            cursor: None,
            chrome_regions: None,
            regions: None,
            viewport: None,
            ime: ImeState::Off,
            ime_area: None,
            ime_requests: Vec::new(),
            composition_end: CompositionEnd::Unreported,
            access: AccessState::Detached,
            pastes: HashSet::new(),
            primary_pastes: HashMap::new(),
            primary_button: PrimaryButton::Up,
            published_selection: None,
            input_consumed: false,
            dialogs: Vec::new(),
            queued: Vec::new(),
            wake: None,
            preferences: OsPreferences::default(),
            gpu: GpuState::default(),
            render_events: Vec::new(),
        }
    }

    fn request(&mut self) -> RequestId {
        let id = RequestId(self.next_request);
        self.next_request += 1;
        id
    }
}

fn utf16_len(text: &str) -> u32 {
    u32::try_from(text.encode_utf16().count()).unwrap_or(u32::MAX)
}

fn pointer_position(event: &CoreInputEvent) -> Option<Point> {
    match event {
        CoreInputEvent::PointerMove(pointer)
        | CoreInputEvent::PointerDown(pointer, _)
        | CoreInputEvent::PointerUp(pointer, _) => Some(pointer.position),
        CoreInputEvent::Scroll { at, .. } => Some(*at),
        _ => None,
    }
}

fn clipboard_intent(
    conventions: aqua_core::EditingConventions,
    event: &CoreInputEvent,
) -> Option<ClipboardCommand> {
    match event {
        CoreInputEvent::KeyDown(key) => conventions.clipboard_command(key),
        _ => None,
    }
}

impl Runtime {
    #[must_use]
    pub fn last_input_consumed(&self) -> bool {
        self.bridge.input_consumed
    }

    #[must_use]
    pub fn chrome_regions(&self) -> Option<&DragRegions> {
        self.bridge.chrome_regions.as_ref()
    }

    pub fn set_chrome_regions(&mut self, regions: Option<DragRegions>) {
        self.bridge.chrome_regions = regions;
    }

    pub fn open_window(&mut self, spec: WindowSpec) -> WindowId {
        let raw = self.bridge.next_window;
        self.bridge.next_window += 1;
        let window = WindowId::new(raw).expect("window ids start at one");
        self.bridge
            .queued
            .push(ShellCommand::CreateWindow { window, spec });
        window
    }

    pub fn submit(&mut self, command: ShellCommand) {
        self.bridge.queued.push(command);
    }

    pub fn request_dialog(&mut self, spec: DialogSpec) -> RequestId {
        let request = self.bridge.request();
        self.bridge
            .queued
            .push(ShellCommand::Dialog { request, spec });
        request
    }

    pub fn take_dialog_outcome(&mut self, request: RequestId) -> Option<DialogOutcome> {
        let index = self
            .bridge
            .dialogs
            .iter()
            .position(|(candidate, _)| *candidate == request)?;
        Some(self.bridge.dialogs.remove(index).1)
    }

    pub fn take_render_events(&mut self) -> Vec<RenderEvent> {
        std::mem::take(&mut self.bridge.render_events)
    }

    #[must_use]
    pub fn os_preferences(&self) -> OsPreferences {
        self.bridge.preferences
    }

    #[must_use]
    pub fn gpu_state(&self) -> &GpuState {
        &self.bridge.gpu
    }

    #[must_use]
    pub fn window(&self) -> Option<WindowId> {
        self.bridge.window
    }

    #[must_use]
    pub fn access_attached(&self) -> bool {
        matches!(self.bridge.access, AccessState::Attached(_))
    }

    fn request_frame(&self, out: &mut RuntimeOutput, reason: FrameReason) {
        if reason.is_empty() {
            return;
        }
        let Some(window) = self.bridge.window else {
            return;
        };
        let merged = out.shell.iter_mut().find_map(|command| match command {
            ShellCommand::RequestFrame {
                window: target,
                reason: existing,
            } if *target == window => Some(existing),
            _ => None,
        });
        match merged {
            Some(existing) => *existing |= reason,
            None => out
                .shell
                .push(ShellCommand::RequestFrame { window, reason }),
        }
    }

    fn bind(&mut self, window: WindowId) {
        self.bridge.window.get_or_insert(window);
    }

    fn shell_input(&mut self, event: &CoreInputEvent, out: &mut RuntimeOutput) {
        if let Some(position) = pointer_position(event) {
            self.bridge.pointer = Some(position);
        }
        let intent = clipboard_intent(self.tree.editing_conventions(), event);
        let middle = match event {
            CoreInputEvent::PointerDown(pointer, PointerButton::Middle) => Some(pointer.position),
            _ => None,
        };
        let consumed = self.handle_input_with_default(event, |runtime| match intent {
            Some(ClipboardCommand::Copy | ClipboardCommand::Cut) => {
                let cut = matches!(intent, Some(ClipboardCommand::Cut));
                let mut redraw = false;
                if let Some(text) = runtime.selected_text() {
                    runtime
                        .bridge
                        .queued
                        .push(ShellCommand::ClipboardWrite { text });
                    redraw = cut
                        && runtime
                            .cut_external_selection()
                            .unwrap_or_else(|| runtime.delete_selected_text());
                }
                Some(redraw)
            }
            Some(ClipboardCommand::Paste) => {
                let request = runtime.bridge.request();
                runtime.bridge.pastes.insert(request);
                runtime
                    .bridge
                    .queued
                    .push(ShellCommand::ClipboardRead { request });
                Some(false)
            }
            None => {
                if let Some(target) = middle.and_then(|at| runtime.primary_paste_at(at)) {
                    let request = runtime.bridge.request();
                    runtime.bridge.primary_pastes.insert(request, target);
                    runtime
                        .bridge
                        .queued
                        .push(ShellCommand::PrimarySelectionRead { request });
                }
                None
            }
        });
        self.bridge.input_consumed = consumed;
        self.bridge.primary_button = match event {
            CoreInputEvent::PointerDown(_, PointerButton::Primary) => PrimaryButton::Down,
            CoreInputEvent::PointerUp(_, PointerButton::Primary) => PrimaryButton::Up,
            _ => self.bridge.primary_button,
        };
        self.publish_primary_selection();
        let reason = self.input_redraw(consumed);
        self.request_frame(out, reason);
    }

    fn publish_primary_selection(&mut self) {
        if self.bridge.primary_button == PrimaryButton::Down {
            return;
        }
        let key = self.selection_key();
        if key == self.bridge.published_selection {
            return;
        }
        self.bridge.published_selection = key;
        if key.is_some()
            && let Some(text) = self.selected_text().filter(|text| !text.is_empty())
        {
            self.bridge
                .queued
                .push(ShellCommand::PrimarySelectionWrite { text });
        }
    }

    fn shell_event(&mut self, event: ShellEvent, out: &mut RuntimeOutput) {
        match event {
            ShellEvent::Input { window, event } => {
                self.bind(window);
                self.shell_input(&event, out);
            }
            ShellEvent::Resized {
                window,
                size,
                scale,
            } => {
                self.bind(window);
                let scale = scale.max(f32::EPSILON);
                self.set_viewport(size.width as f32 / scale, size.height as f32 / scale, scale);
                self.request_frame(out, FrameReason::RESIZE);
            }
            ShellEvent::Frame {
                window,
                presentation,
            } => {
                self.bind(window);
                self.frame(presentation, out);
            }
            ShellEvent::Visibility { window, visible } => {
                self.bind(window);
                self.bridge.visible = visible;
                if visible {
                    self.request_frame(out, FrameReason::EXPOSE);
                }
            }
            ShellEvent::Maximized { window, .. } => self.bind(window),
            ShellEvent::CaptionHover { window, .. } => self.bind(window),
            ShellEvent::CloseRequested(window) => {
                out.shell.push(ShellCommand::CloseWindow(window));
            }
            ShellEvent::Destroyed(window) => {
                if self.bridge.window == Some(window) {
                    self.bridge.window = None;
                    out.shell.push(ShellCommand::Quit);
                }
            }
            ShellEvent::Preferences(preferences) => {
                self.set_motion_policy(preferences.reduced_motion);
                self.set_text_scale(preferences.text_scale.factor());
                self.bridge.preferences = preferences;
                self.request_frame(out, FrameReason::MATERIAL);
            }
            ShellEvent::Clipboard {
                request,
                text,
                image,
                paths,
            } => {
                if let Some(target) = self.bridge.primary_pastes.remove(&request) {
                    if text
                        .as_deref()
                        .is_some_and(|text| self.paste_primary_selection(target, text))
                    {
                        self.request_frame(out, FrameReason::INPUT);
                    }
                } else if self.bridge.pastes.remove(&request) {
                    let redraw = self.paste_clipboard(ClipboardPaste {
                        text: text.map(std::sync::Arc::from),
                        image: image.and_then(|image| {
                            aqua_ui::input::PasteImage::new(image.width, image.height, image.rgba)
                        }),
                        paths: paths
                            .into_iter()
                            .map(std::path::PathBuf::from)
                            .collect::<Vec<_>>()
                            .into(),
                    });
                    if redraw {
                        self.request_frame(out, FrameReason::INPUT);
                    }
                }
            }
            ShellEvent::FileDrop { window, event } => {
                self.bind(window);
                self.file_drop(event, out);
            }
            ShellEvent::Dialog { request, outcome } => {
                self.bridge.dialogs.push((request, outcome));
                self.request_frame(out, FrameReason::INPUT);
            }
        }
    }

    fn file_drop(&mut self, event: FileDropEvent, out: &mut RuntimeOutput) {
        let position = self.bridge.pointer.unwrap_or(Point::new(0.0, 0.0));
        let paths = |paths: Vec<String>| -> Vec<std::path::PathBuf> {
            paths.into_iter().map(std::path::PathBuf::from).collect()
        };
        let handled = match (event, self.bridge.drag) {
            (FileDropEvent::Hover { paths: list }, DragState::Idle) => {
                self.bridge.drag = DragState::Hovering;
                self.external_file_drag(ExternalFileDragEvent::Enter {
                    paths: paths(list),
                    position,
                })
            }
            (FileDropEvent::Hover { .. }, DragState::Hovering) => {
                self.external_file_drag(ExternalFileDragEvent::Move { position })
            }
            (FileDropEvent::Drop { paths: list }, DragState::Hovering) => {
                self.bridge.drag = DragState::Idle;
                let submitted = self.external_file_drag(ExternalFileDragEvent::Submit { position });
                let dropped = self.drop_files_at(paths(list), Some(position));
                submitted || dropped
            }
            (FileDropEvent::Drop { paths: list }, DragState::Idle) => {
                self.drop_files_at(paths(list), Some(position))
            }
            (FileDropEvent::Cancel, DragState::Hovering) => {
                self.bridge.drag = DragState::Idle;
                self.external_file_drag(ExternalFileDragEvent::Exit)
            }
            (FileDropEvent::Cancel, DragState::Idle) => false,
        };
        if handled {
            self.request_frame(out, FrameReason::INPUT);
        }
    }

    fn ime_event(&mut self, event: ImeEvent, out: &mut RuntimeOutput) {
        let routed = match event {
            ImeEvent::Composition(composition) => {
                self.bridge.composition_end = CompositionEnd::Reported;
                CoreInputEvent::Ime(composition)
            }
            ImeEvent::Replace { range, text } => CoreInputEvent::ImeReplace {
                start: range.start,
                end: range.end,
                text,
            },
            ImeEvent::Select { range, reversed } => CoreInputEvent::ImeSelect {
                start: range.start,
                end: range.end,
                reversed,
            },
        };
        let consumed = self.handle_input(&routed);
        let reason = self.input_redraw(consumed);
        self.request_frame(out, reason);
    }

    fn access_action(&mut self, action: AccessAction, out: &mut RuntimeOutput) {
        self.apply_access(&action);
        self.request_frame(out, FrameReason::INPUT);
    }

    fn gpu_event(&mut self, event: GpuEvent, out: &mut RuntimeOutput) {
        match event {
            GpuEvent::FrameExecuted { report, .. } => self.bridge.gpu.report = Some(report),
            GpuEvent::Presented(frame) => self.bridge.gpu.presented = Some(frame),
            GpuEvent::DeviceLost => self.bridge.gpu.lost = true,
            GpuEvent::DeviceRecovered => {
                self.bridge.gpu.lost = false;
                self.request_frame(out, FrameReason::EXPOSE);
            }
        }
    }

    fn render_event(&mut self, event: RenderEvent, out: &mut RuntimeOutput) {
        if matches!(event, RenderEvent::DeviceRecovered) {
            self.request_frame(out, FrameReason::EXPOSE);
        }
        if self.deliver_motion_event(&event) {
            self.request_frame(out, FrameReason::DAMAGE);
        }
        if let RenderEvent::Diagnostic(diagnostic) = event {
            self.report_render(diagnostic);
        }
        self.bridge.render_events.push(event);
    }

    fn tick(&mut self, now: Instant, out: &mut RuntimeOutput) {
        self.advance_clock(now.as_secs_f64());
        if self.bridge.wake.is_some_and(|wake| wake <= now) {
            self.bridge.wake = None;
            self.request_frame(out, FrameReason::ANIMATION);
        }
    }

    fn frame(&mut self, presentation: Instant, out: &mut RuntimeOutput) {
        self.advance_clock(presentation.as_secs_f64());
        if !self.bridge.visible {
            return;
        }
        let deadline = match self.build_frame() {
            Ok(deadline) => deadline,
            Err(error) => {
                self.work
                    .reports
                    .push(format!("aqua: build failed: {error}"));
                None
            }
        };
        let wake = deadline.map(Instant::from_secs_f64);
        self.bridge.wake = wake;
        out.wake_at = wake;
        self.emit_render(out);
        self.emit_access(out);
    }

    fn emit_render(&mut self, out: &mut RuntimeOutput) {
        let viewport = (Size::new(self.viewport.w, self.viewport.h), self.scale);
        if self.bridge.viewport != Some(viewport) {
            self.bridge.viewport = Some(viewport);
            out.render.push(RenderCommand::Viewport {
                size: viewport.0,
                scale: viewport.1,
            });
        }
        let diff = emit_scene_diff(&mut self.frame.scene);
        if !diff.is_empty() {
            out.render.push(RenderCommand::Scene(diff));
        }
        out.render.extend(self.motion_commands());
    }

    fn emit_access(&mut self, out: &mut RuntimeOutput) {
        let AccessState::Attached(sent) = self.bridge.access else {
            return;
        };
        let Some(root) = self.tree.root() else {
            return;
        };
        let key = AccessKey {
            epoch: self.tree.invalidation_epoch(),
            focus: self.tree.focused().unwrap_or(root),
            scale_bits: self.scale.to_bits(),
        };
        if sent == Some(key) {
            return;
        }
        let Some((root, focus, nodes)) = self.a11y_nodes() else {
            return;
        };
        self.bridge.access = AccessState::Attached(Some(key));
        out.access = Some(AccessTreeUpdate { root, focus, nodes });
    }

    fn ime_probe(&self) -> Option<ImeProbe> {
        let node = self.tree.focused()?;
        if !self.text_input_allowed() {
            return None;
        }
        let NodeKind::Text(text) = &self.tree.get(node)?.kind else {
            return None;
        };
        let TextBacking::Editable(editor) = &text.backing else {
            return None;
        };
        let selection = editor.selection();
        Some(ImeProbe {
            node,
            traits: self.ime_traits(node),
            revision: editor.revision(),
            anchor: selection.anchor,
            caret: selection.caret,
            composing: editor.is_composing(),
            area: self.ime_anchor(),
            layout: self.text.entries.get(&node).map(|entry| LayoutKey {
                run: entry.run,
                revision: entry.registry_rev,
                scroll_bits: entry.scroll_x.to_bits(),
            }),
        })
    }

    fn ime_document(&self, area: Option<Rect>) -> Option<ImeDocument> {
        let surroundings = aqua_ui::events::ime_surroundings(&self.tree)?;
        let window_end = surroundings.window_start
            + u32::try_from(surroundings.text.encode_utf16().count()).unwrap_or(u32::MAX);
        let geometry = self.ime_geometry(surroundings.node, surroundings.window_start..window_end);
        Some(ImeDocument {
            geometry,
            window_start: surroundings.window_start,
            total_len: surroundings.total_len,
            text: surroundings.text,
            selection: Utf16Range::new(surroundings.selection.0, surroundings.selection.1),
            selection_reversed: surroundings.reversed,
            traits: self.ime_traits(surroundings.node),
            area: area.unwrap_or(Rect {
                x: 0.0,
                y: 0.0,
                w: 0.0,
                h: 0.0,
            }),
        })
    }

    fn ime_traits(&self, node: NodeId) -> ImeTraits {
        match self.tree.get(node).map(|record| &record.kind) {
            Some(NodeKind::Text(text)) => ImeTraits {
                purpose: match text.password {
                    true => aqua_core::TextPurpose::Password,
                    false => text.purpose,
                },
                multiline: text.multiline(),
            },
            _ => ImeTraits::default(),
        }
    }

    fn ime_geometry(&self, node: NodeId, window: std::ops::Range<u32>) -> ImeGeometry {
        let empty = ImeGeometry::UNAVAILABLE;
        let Some(record) = self.tree.get(node) else {
            return empty;
        };
        let NodeKind::Text(text) = &record.kind else {
            return empty;
        };
        let (Some(entry), Some(transform)) = (
            self.text.entries.get(&node),
            self.tree.visual_transform(node),
        ) else {
            return empty;
        };
        let guard = self.runs.lock();
        let Some(handle) = guard.resolve(entry.run) else {
            return empty;
        };
        let source = match &text.backing {
            TextBacking::Editable(editor) => editor.display_text(),
            TextBacking::Static(model) => model.text().to_owned(),
        };
        let preedit = utf16_len(&source).saturating_sub(utf16_len(text.text()));
        let window = window.start..window.end.saturating_add(preedit);
        let placeholder = text.is_placeholder();
        let Some(padding) = self.tree.padding(node) else {
            return empty;
        };
        let place = |x: f32, y: f32| {
            transform.apply(Point::new(
                padding.left - entry.scroll_x + x / self.scale,
                padding.top + y / self.scale,
            ))
        };
        let mut counted = (0usize, 0u32);
        let mut units = |byte: usize| {
            let byte = byte.min(source.len());
            let (from, base) = match byte >= counted.0 {
                true => counted,
                false => (0, 0),
            };
            let added = source.get(from..byte).map_or(0, utf16_len);
            counted = (byte, base.saturating_add(added));
            counted.1
        };
        let lines = handle
            .layout
            .caret_stops()
            .into_iter()
            .filter_map(|line| {
                let top = place(0.0, line.y_top).y;
                let bottom = place(0.0, line.y_top + line.height).y;
                let stops: Vec<ImeStop> = line
                    .stops
                    .iter()
                    .filter(|(byte, _)| !placeholder || *byte == 0)
                    .map(|(byte, x)| ImeStop {
                        offset: units(*byte),
                        x: place(*x, line.y_top).x,
                    })
                    .filter(|stop| window.contains(&stop.offset) || stop.offset == window.end)
                    .collect();
                (!stops.is_empty()).then_some(ImeLine { top, bottom, stops })
            })
            .collect();
        let clip = self.tree.observe_clip(node);
        ImeGeometry {
            clip: self
                .tree
                .visual_rect(node)
                .map_or(clip, |rect| clip.intersect(rect)),
            lines,
        }
    }

    pub fn commit_composition(&mut self) -> Result<(), ImeRequestError> {
        self.request_composing(ImeCommand::CommitComposition)
    }

    pub fn cancel_composition(&mut self) -> Result<(), ImeRequestError> {
        self.request_composing(ImeCommand::CancelComposition)
    }

    pub fn reconvert_selection(&mut self) -> Result<(), ImeRequestError> {
        match self.bridge.ime {
            ImeState::On(probe) if probe.traits.purpose == aqua_core::TextPurpose::Password => {
                Err(ImeRequestError::SecureInput)
            }
            ImeState::On(_) => {
                self.bridge.ime_requests.push(ImeCommand::Reconvert);
                Ok(())
            }
            ImeState::Off => Err(ImeRequestError::NoTextInput),
        }
    }

    fn request_composing(&mut self, command: ImeCommand) -> Result<(), ImeRequestError> {
        match self.bridge.ime {
            ImeState::On(probe) if probe.composing => {
                self.bridge.ime_requests.push(command);
                Ok(())
            }
            ImeState::On(_) => Err(ImeRequestError::NoComposition),
            ImeState::Off => Err(ImeRequestError::NoTextInput),
        }
    }

    fn settle_composition(&mut self, probe: Option<ImeProbe>, out: &mut RuntimeOutput) {
        let ended = std::mem::take(&mut self.bridge.composition_end);
        let ImeState::On(previous) = self.bridge.ime else {
            return;
        };
        match probe {
            Some(probe) if probe.same_field(previous) => {
                if previous.composing && !probe.composing && ended == CompositionEnd::Unreported {
                    out.ime.push(ImeCommand::CancelComposition);
                }
            }
            Some(_) | None => {
                self.bridge.ime_requests.clear();
                if aqua_ui::events::commit_composition(&mut self.tree, previous.node) {
                    let reason = self.input_redraw(true);
                    self.request_frame(out, reason);
                }
            }
        }
    }

    fn sync_ime(&mut self, out: &mut RuntimeOutput) {
        let probe = self.ime_probe();
        self.settle_composition(probe, out);
        let probe = self.ime_probe();
        let state = self.bridge.ime;
        let command = match (state, probe) {
            (ImeState::Off, None) => None,
            (ImeState::On(_), None) => {
                self.bridge.ime = ImeState::Off;
                Some(ImeCommand::Disable)
            }
            (ImeState::Off, Some(probe)) => self.ime_document(probe.area).map(|document| {
                self.bridge.ime = ImeState::On(probe);
                ImeCommand::Enable(document)
            }),
            (ImeState::On(previous), Some(probe)) if previous == probe => None,
            (ImeState::On(previous), Some(probe)) => {
                self.ime_document(probe.area).map(|document| {
                    self.bridge.ime = ImeState::On(probe);
                    match probe.same_field(previous) {
                        true => ImeCommand::Update(document),
                        false => ImeCommand::Enable(document),
                    }
                })
            }
        };
        out.ime.extend(command);
        out.ime.append(&mut self.bridge.ime_requests);
        let area = probe.and_then(|probe| probe.area);
        if area.is_some() && area != self.bridge.ime_area {
            out.ime_area = area;
        }
        self.bridge.ime_area = area;
    }

    fn sync_shell(&mut self, out: &mut RuntimeOutput) {
        let Some(window) = self.bridge.window else {
            return;
        };
        let cursor = self.cursor();
        if self.bridge.cursor != Some(cursor) {
            self.bridge.cursor = Some(cursor);
            out.shell.push(ShellCommand::SetCursor {
                window,
                icon: cursor,
            });
        }
        if self.bridge.regions != self.bridge.chrome_regions {
            self.bridge.regions = self.bridge.chrome_regions.clone();
            if let Some(regions) = self.bridge.regions.clone() {
                out.shell
                    .push(ShellCommand::SetDragRegions { window, regions });
            }
        }
    }
}

impl Machine for Runtime {
    type Input = RuntimeInput;
    type Output = RuntimeOutput;

    fn step(&mut self, input: RuntimeInput) -> RuntimeOutput {
        let mut out = RuntimeOutput::default();
        match input {
            RuntimeInput::Shell(event) => self.shell_event(event, &mut out),
            RuntimeInput::Ime(event) => self.ime_event(event, &mut out),
            RuntimeInput::Access(action) => self.access_action(action, &mut out),
            RuntimeInput::AccessClient { connected } => {
                self.bridge.access = match connected {
                    true => AccessState::Attached(None),
                    false => AccessState::Detached,
                };
                self.request_frame(&mut out, FrameReason::EXPLICIT);
            }
            RuntimeInput::Gpu(event) => self.gpu_event(event, &mut out),
            RuntimeInput::Render(event) => self.render_event(event, &mut out),
            RuntimeInput::Tick(now) => self.tick(now, &mut out),
        }
        self.sync_ime(&mut out);
        self.sync_shell(&mut out);
        out.shell
            .splice(0..0, std::mem::take(&mut self.bridge.queued));
        out
    }
}
