#[cfg(target_arch = "wasm32")]
macro_rules! eprintln {
    () => {
        $crate::web::console::line("")
    };
    ($($argument:tt)*) => {
        $crate::web::console::line(&::std::format!($($argument)*))
    };
}
macro_rules! zone {
    ($name:literal) => {
        #[cfg(feature = "tracy")]
        let _zone = ::tracy_client::Client::running()
            .map(|client| client.span(::tracy_client::span_location!($name), 0));
    };
}
macro_rules! host_module {
    ($name:ident) => {
        #[cfg(feature = "host")]
        pub mod $name;
        #[cfg(not(feature = "host"))]
        #[allow(dead_code, unused_imports)]
        mod $name;
    };
}
macro_rules! host_export {
    ($($item:tt)*) => {
        #[cfg(feature = "host")]
        pub use $($item)*;
        #[cfg(not(feature = "host"))]
        #[allow(unused_imports)]
        pub(crate) use $($item)*;
    };
}

host_export!(aqua_core::{ColorProfile, EditingConventions});
host_module!(app);
host_module!(backdrop);
host_module!(coalesce);
host_module!(config);
host_module!(debug);
host_module!(error);
host_module!(factory);
host_module!(images);
host_module!(inbox);
host_module!(keys);
host_module!(latency);
host_module!(mailbox);
host_module!(mem_probe);
host_module!(native);
host_module!(native_window);
host_module!(paste);
host_module!(popup);
host_module!(profile);
host_module!(render);
host_module!(runtime);
host_module!(switches);
host_module!(zoom);
pub(crate) mod desktop;
mod services;
#[cfg(feature = "testing")]
pub mod testing;
pub mod theme;
host_module!(touch);
host_module!(ui_app);
host_module!(worker);
#[cfg(target_arch = "wasm32")]
pub mod web;
#[cfg(any(target_arch = "wasm32", test))]
#[path = "web/access_model.rs"]
pub(crate) mod web_access_model;

pub use app::App;
host_export!(app::{Context, IntoView, Program, ReactiveView});
host_export!(aqua_protocol::chrome::{CaptionControl, CaptionRegion, DragRegions});
host_export!(aqua_protocol::PhysicalPosition);
host_export!(aqua_reactive::collection::{Changes, Collection, CollectionError, Delta, Query});
host_export!(aqua_reactive::{Deps, EffectHandle, ReadSignal, Stored, Tracked, WriteSignal});
host_export!(aqua_shell::{AppId, AppIdError});
host_export!(aqua_ui::element::{Container, Element});
host_export!(aqua_ui::live::LiveList);
host_export!(aqua_ui::motion::{
    Animate, Easing, Motion, MotionTheme, MotionToken, Presence, SpringParams,
});
pub use aqua_ui::program as property;
host_export!(aqua_ui::region::When);
pub use backdrop::Backdrop;
host_export!(backdrop::{LinuxBackdrop, MacosBackdrop, Vibrancy, WindowsBackdrop});
pub use config::{Config, Window, WindowTitlebar as Titlebar};
host_export!(config::{
    AquaConfig, ConfigError, Material, ResolvedConfig, ResolvedMaterial,
});
pub use error::Error;
host_export!(factory::{fr, Column, ColumnBuilder, ColumnWidth, List, MotionKit, Table});
host_export!(inbox::AquaUserEvent);
host_export!(runtime::{
    run_headless_externals, AccessSink, AppCtx, Application, Aqua, ExternalFileDrag, ExternalFrame,
    ImeSink, MotionPreference,
});
pub use services::Scope;
pub use theme::{Appearance, Theme};
host_export!(theme::{provide_theme, AppTheme, ThemeHandle});
host_export!(ui_app::{UiApp, UiAppError});

host_export!(aqua_protocol::{Instant, RuntimeInput, RuntimeOutput});
host_export!(aqua_runtime::Scheduler);

host_export!(aqua_ui::element::ui as ui_builders);
host_export!(aqua_ui::style::{auto, pct, px, Axis, Style, Typography});
host_export!(aqua_ui::style::{
    Border, Edges, Length, Offset, Paint, Radius, Shadow, ShadowLayer, Spacing
});
host_export!(aqua_ui::ActivationSource);

pub mod ui {
    pub use aqua_ui::theme::ControlTheme;
    pub struct TextInput;
    impl TextInput {
        #[expect(
            clippy::new_ret_no_self,
            reason = "TextInput constructs a bound Text builder"
        )]
        pub fn new(
            value: (
                aqua_reactive::ReadSignal<String>,
                aqua_reactive::WriteSignal<String>,
            ),
        ) -> Text {
            Text::input().bind(value)
        }
    }
    pub use aqua_ui::collection::{fr, Column, ColumnBuilder, ColumnWidth, List, Table};
    pub use aqua_ui::controls::{Control, ResizeHandle, SelectOption, SliderRange};
    pub use aqua_ui::element::{
        Button, Canvas, Checkbox, Container, Dropdown, Dynamic, Element, Fragment, Media, Scroll,
        Slider, Tabs, Text, Viewport3D,
    };
    pub use aqua_ui::live::LiveList;
    pub use aqua_ui::popup::{PopupFocus, PopupOptions, ReactivePopup as Popup, Tooltip};
    pub use aqua_ui::program as property;
    pub use aqua_ui::region::When;
}

pub mod state {
    pub use crate::mailbox::{Mailbox, SendError, Sender};
    pub use crate::Scope;
    pub use aqua_reactive::collection::{Changes, Collection, CollectionError, Delta, Query};
    pub use aqua_reactive::{
        Change, Deps, EffectHandle, FlushReport, ReadSignal, Resource, ResourceState, Stored,
        Tracked, WriteSignal,
    };
}

pub mod style {
    pub use aqua_core::{
        BackgroundPaint, BackgroundStop, GradientColorSpace, HslTextColor, Hsla, Insets, Oklch,
        Point, Rect, Size, Srgba8,
    };
    pub use aqua_text::FontWeight;
    pub use aqua_ui::collection::fr;
    pub use aqua_ui::style::{
        auto, fit_content, max_content, min_content, pct, px, Align, Axis, Border, Extent, Justify,
        Length, Paint, Shadow, ShadowLayer, Style, Typography,
    };
    pub use aqua_ui::{
        AlignContent, AlignItems, AlignSelf, FlexDirection, FlexWrap, JustifyContent,
    };
}

pub mod motion {
    pub use aqua_ui::motion::SpringParams as Spring;
    pub use aqua_ui::motion::{
        Animate, Easing, Motion, MotionTheme, MotionToken, Presence, SpringParams,
    };
}

pub mod window {
    pub use crate::backdrop::{Backdrop, LinuxBackdrop, MacosBackdrop, Vibrancy, WindowsBackdrop};
    pub use crate::config::{Window, WindowTitlebar as Titlebar};
    pub use crate::services::{ResolvedBackdrop, WindowState};
    pub use aqua_protocol::chrome::{CaptionControl, CaptionRegion, DragRegions};
    pub use aqua_protocol::PhysicalPosition;
}

pub mod input {
    pub use aqua_core::{
        InputEvent, Key, KeyEvent, Modifiers, NamedKey, PointerButton, PointerEvent,
    };
    pub use aqua_ui::input::{DragPayload, Shortcut};
}

pub mod platform {
    pub use crate::desktop::{DesktopFailure, DesktopRequest};
    #[cfg(target_os = "linux")]
    pub use crate::native::platform::shell::capability::{
        text_input_capability, TextInputCapability,
    };
    #[cfg(target_os = "macos")]
    pub use crate::native::platform::shell::drag_out;
    #[cfg(target_os = "macos")]
    pub use crate::native::platform::shell::menu;
    pub use crate::native::platform::shell::open::{OpenError, OpenTarget};
    #[cfg(target_os = "ios")]
    pub use crate::native::platform::shell::{device, drag_out, passkeys, push, web_sign_in};
    #[cfg(target_os = "linux")]
    pub use crate::native::platform::shell::{drag_out, instance};
    pub use crate::services::{
        Capability, CapabilityError, ClipboardContents, ClipboardFailure, ClipboardOperation,
        ClipboardService, DialogService, DropService, Dropped, FileDialog, FileDialogError,
        NotificationService, PickedFile, PickedFolder, Platform, Preferences, SaveOutcome,
    };
    pub use aqua_protocol::prefs::{
        PrefState, PreferenceSource, SystemPrefs as OsPreferences, TextScale,
    };
    pub use aqua_protocol::{BadgeError, DisplayInfo, TaskbarBadge};
    pub use aqua_shell::notifications::{
        AppIdentity, Notification, NotificationAction, NotificationError, NotificationResponse,
    };
    pub use aqua_shell::picker::{DialogCapability, DialogRequest, FileFilter};
    pub use aqua_shell::services::{
        Clipboard, ClipboardBackend, ClipboardError, ClipboardImage, DroppedContent,
    };
    pub use aqua_shell::{AppId, AppIdError};
    #[cfg(windows)]
    pub use aqua_shell_win32::{drag_out, instance};
}

#[macro_export]
macro_rules! include_shader {
    ($entry:literal) => {{
        #[cfg(windows)]
        let dxbc = include_bytes!(concat!(env!("OUT_DIR"), "/", $entry, ".dxbc"));
        #[cfg(not(windows))]
        let dxbc = &[];
        #[cfg(target_vendor = "apple")]
        let msl = include_str!(concat!(env!("OUT_DIR"), "/", $entry, ".metal"));
        #[cfg(not(target_vendor = "apple"))]
        let msl = "";
        #[cfg(not(any(windows, target_vendor = "apple", target_arch = "wasm32")))]
        let spirv = include_bytes!(concat!(env!("OUT_DIR"), "/", $entry, ".spv"));
        #[cfg(any(windows, target_vendor = "apple", target_arch = "wasm32"))]
        let spirv = &[];
        #[cfg(target_arch = "wasm32")]
        let wgsl = include_str!(concat!(env!("OUT_DIR"), "/", $entry, ".wgsl"));
        #[cfg(not(target_arch = "wasm32"))]
        let wgsl = "";
        $crate::gpu::CompiledShader {
            entry: include_str!(concat!(env!("OUT_DIR"), "/", $entry, ".entry")),
            dxbc,
            spirv,
            msl,
            wgsl,
        }
    }};
}

pub mod gpu {
    pub use aqua_core::shader::{CustomPass, FragmentShader, ReferenceShader};
    pub use aqua_graph::{CompiledShader, CustomPassSpec, CustomShaderId};
    pub use aqua_protocol::SurfaceId as SurfaceHandle;
}

pub mod assets {
    pub use crate::images::{
        ImageAssetBudget, ImageAssetError, ImageAssetStats, ImageAssets, ImageHandle, ImageStatus,
        ImageSubscription, ReplaceFrameError, VideoSurface,
    };
}

#[cfg(feature = "host")]
pub mod prelude {
    pub use crate::config::{Theme, Titlebar};
    pub use crate::images::{
        ImageAssetBudget, ImageAssetError, ImageAssets, ImageHandle, ImageStatus,
        ImageSubscription, ManagedUiApp, ReplaceFrameError, VideoSurface,
    };
    pub use crate::mailbox::{Mailbox, SendError, Sender};
    pub use crate::native::platform::shell::icon::{file_icon, FileIcon};
    #[cfg(target_vendor = "apple")]
    pub use crate::native::platform::shell::notifications::activation::{
        handle_launch, Activation, Launch,
    };
    #[cfg(target_vendor = "apple")]
    pub use crate::native::platform::shell::notifications::NotificationCenter;
    pub use crate::native::platform::shell::open::{OpenError, OpenTarget};
    pub use crate::{
        auto, fr, pct, provide_theme, px, ui_builders as ui, App, AppCtx, AppTheme, Appearance,
        Application, Aqua, AquaConfig, AquaUserEvent, Axis, Backdrop, CaptionControl,
        CaptionRegion, Collection, Column, ColumnBuilder, ColumnWidth, Config, Container, Context,
        Deps, DragRegions, Element, Error, ExternalFrame, IntoView, LinuxBackdrop, List, LiveList,
        MacosBackdrop, Material, Program, ReactiveView, ReadSignal, ResolvedMaterial, Scope,
        Stored, Style, Table, ThemeHandle, Tracked, Typography, UiApp, UiAppError, Vibrancy, When,
        Window, WindowsBackdrop, WriteSignal,
    };
    pub use aqua_core::image::*;
    pub use aqua_core::scene::{SnapshotTransition, TextColorMap};
    pub use aqua_core::vector::*;
    pub use aqua_core::{
        CursorIcon, DisplayItem, ImeEvent, InputEvent, Key, KeyEvent, Modifiers, NamedKey, NodeId,
        Oklch, Point, PointerButton, PointerEvent, Rect, Srgba8, TextRun,
    };
    #[cfg(target_os = "linux")]
    pub use aqua_portal::notifications::activation::{handle_launch, Activation, Launch};
    #[cfg(target_os = "linux")]
    pub use aqua_portal::notifications::NotificationCenter;
    pub use aqua_protocol::prefs::{
        PrefState, PreferenceSource, SystemPrefs as OsPreferences, TextScale,
    };
    pub use aqua_protocol::{
        A11yAction, A11yActionRequest, A11yNode, AccessRevision, AquaWindowId, BadgeError,
        DisplayInfo, FrameReason, MaterialCapability, ObservedWindowState, TaskbarBadge,
        WindowEvent, WindowMaterial, WindowOptions, WindowRequest,
    };
    pub use aqua_protocol::{Instant, RuntimeInput, RuntimeOutput};
    pub use aqua_protocol::{LayerItem, RenderDiagnostic, RenderDiagnosticKind, VectorFeature};
    pub use aqua_reactive::{FlushReport, GraphDiagnostic, Runtime as ReactiveRuntime, WriteSite};
    pub use aqua_runtime::{Diagnostic, FrameCause, LocatedRender, Scheduler, Work};
    pub use aqua_scene::Scene;
    pub use aqua_shell::notifications::{
        AppIdentity, Notification, NotificationAction, NotificationError, NotificationResponse,
    };
    pub use aqua_shell::picker::{DialogCapability, DialogRequest, FileFilter};
    pub use aqua_shell::services::{Clipboard, ClipboardBackend, ClipboardError, ClipboardImage};
    #[cfg(windows)]
    pub use aqua_shell_win32::notifications::activation::{handle_launch, Activation, Launch};
    #[cfg(windows)]
    pub use aqua_shell_win32::notifications::NotificationCenter;
    pub use aqua_text::document::{
        CheckedSources, CopySubstitution, SelectionBinding, SelectionDocument, SelectionDocumentId,
        SelectionSource, SelectionSourceError, SelectionSourceId, SourcePosition, SourceSelection,
        SourceSlice,
    };
    pub use aqua_text::{
        FontFamily, FontSlant, FontStretch, FontWeight, InlineCellError, Selection, SharedFonts,
        SharedRuns, StyledSpan, TextEditor, TextLayout, TextStyle,
    };
    pub use aqua_ui::controls::{Control, ResizeHandle, SelectOption, SliderRange};
    pub use aqua_ui::element::ui as ui_builders;
    pub use aqua_ui::input::{
        CaptureRequest, ClipboardPaste, DragPayload, DragRequest, EditorSnapshot, EventPhase,
        FocusRequest, InputKind, InputResponse, PasteImage, RoutedEvent, RoutedInput, Shortcut,
        TextEdit,
    };
    pub use aqua_ui::popup::{PopupFocus, PopupOptions};
    pub use aqua_ui::{CauseKind, UiDiagnostic};
}

host_export!(images::{
    ImageAssetBudget, ImageAssetError, ImageAssetStats, ImageAssets, ImageHandle, ImageStatus,
    ImageSubscription, ManagedUiApp, ReplaceFrameError, VideoSurface,
});
