pub use aqua_core::{ColorProfile, EditingConventions};
pub mod app;
pub mod backdrop;
pub mod coalesce;
pub mod config;
pub mod debug;
pub mod error;
pub mod factory;
pub mod images;
pub mod inbox;
pub mod keys;
pub mod latency;
pub mod mailbox;
pub mod mem_probe;
pub mod native;
pub mod native_window;
pub mod paste;
pub mod profile;
pub mod render;
pub mod runtime;
mod services;
#[cfg(feature = "testing")]
pub mod testing;
pub mod theme;
pub mod ui_app;
pub mod worker;

pub use app::{App, Context, IntoView, Program, ReactiveView};
pub use aqua_protocol::chrome::{CaptionControl, CaptionRegion, DragRegions};
pub use aqua_protocol::PhysicalPosition;
pub use aqua_reactive::collection::{Changes, Collection, CollectionError, Delta, Query};
pub use aqua_reactive::{Deps, EffectHandle, ReadSignal, Stored, Tracked, WriteSignal};
pub use aqua_shell::{AppId, AppIdError};
pub use aqua_ui::element::{Container, Element};
pub use aqua_ui::live::LiveList;
pub use aqua_ui::motion::{
    Animate, Easing, Motion, MotionTheme, MotionToken, Presence, SpringParams,
};
pub use aqua_ui::program as property;
pub use aqua_ui::region::When;
pub use backdrop::{Backdrop, LinuxBackdrop, MacosBackdrop, Vibrancy, WindowsBackdrop};
pub use config::{
    AquaConfig, Config, ConfigError, Material, ResolvedConfig, ResolvedMaterial, Theme, Titlebar,
    Window,
};
pub use error::Error;
pub use factory::{fr, Column, ColumnBuilder, ColumnWidth, List, MotionKit, Table};
pub use inbox::AquaUserEvent;
pub use runtime::{
    run_headless_externals, AccessSink, AppCtx, Application, Aqua, ExternalFileDrag, ExternalFrame,
    ImeSink,
};
pub use services::Scope;
pub use theme::{provide_theme, AppTheme, Appearance, ThemeHandle};
pub use ui_app::{UiApp, UiAppError};

pub use aqua_protocol::{Instant, RuntimeInput, RuntimeOutput};
pub use aqua_runtime::Scheduler;

pub use aqua_ui::element::ui as ui_builders;
pub use aqua_ui::style::{auto, pct, px, Axis, Style, Typography};
pub use aqua_ui::style::{Border, Length, Paint, Shadow, ShadowLayer};
pub use aqua_ui::ActivationSource;

pub mod ui {
    pub struct TextInput;
    impl TextInput {
        pub fn new(
            value: (
                aqua_reactive::ReadSignal<String>,
                aqua_reactive::WriteSignal<String>,
            ),
        ) -> Text {
            Text::builder().bind(value)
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
        Deps, EffectHandle, FlushReport, ReadSignal, Resource, ResourceState, Stored, Tracked,
        WriteSignal,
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
        auto, pct, px, Align, Axis, Border, Justify, Length, Paint, Shadow, ShadowLayer, Style,
        Typography,
    };
    pub use aqua_ui::{
        AlignContent, AlignItems, AlignSelf, FlexDirection, FlexWrap, JustifyContent,
    };
}

pub mod motion {
    pub use aqua_ui::motion::{
        Animate, Easing, Motion, MotionTheme, MotionToken, Presence, SpringParams,
    };
}

pub mod window {
    pub use crate::backdrop::{Backdrop, LinuxBackdrop, MacosBackdrop, Vibrancy, WindowsBackdrop};
    pub use crate::config::{Titlebar, Window};
    pub use crate::services::{ResolvedBackdrop, WindowState};
    pub use aqua_protocol::chrome::{CaptionControl, CaptionRegion, DragRegions};
}

pub mod input {
    pub use aqua_core::{Key, KeyEvent, Modifiers, NamedKey, PointerButton, PointerEvent};
    pub use aqua_ui::input::{DragPayload, Shortcut};
}

pub mod platform {
    pub use crate::native::platform::shell::open::{OpenError, OpenTarget};
    pub use crate::services::{
        Capability, CapabilityError, ClipboardService, DialogService, FileDialog, FileDialogError,
        NotificationService, Platform, Preferences,
    };
    pub use aqua_protocol::prefs::{
        PrefState, PreferenceSource, SystemPrefs as OsPreferences, TextScale,
    };
    pub use aqua_protocol::{BadgeError, DisplayInfo, TaskbarBadge};
    pub use aqua_shell::notifications::{
        AppIdentity, Notification, NotificationAction, NotificationError, NotificationResponse,
    };
    pub use aqua_shell::picker::{DialogCapability, DialogRequest, FileFilter};
    pub use aqua_shell::services::{Clipboard, ClipboardBackend};
    pub use aqua_shell::{AppId, AppIdError};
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
        #[cfg(not(any(windows, target_vendor = "apple")))]
        let spirv = include_bytes!(concat!(env!("OUT_DIR"), "/", $entry, ".spv"));
        #[cfg(any(windows, target_vendor = "apple"))]
        let spirv = &[];
        $crate::gpu::CompiledShader {
            entry: include_str!(concat!(env!("OUT_DIR"), "/", $entry, ".entry")),
            dxbc,
            spirv,
            msl,
        }
    }};
}

pub mod gpu {
    pub use aqua_core::shader::{CustomPass, FragmentShader, ReferenceShader};
    pub use aqua_graph::{CompiledShader, CustomPassSpec, CustomShaderId};
}

pub mod assets {
    pub use crate::images::{
        ImageAssetBudget, ImageAssetError, ImageAssetStats, ImageAssets, ImageHandle, ImageStatus,
        ImageSubscription,
    };
}

pub mod prelude {
    pub use crate::images::{
        ImageAssetBudget, ImageAssetError, ImageAssets, ImageHandle, ImageStatus,
        ImageSubscription, ManagedUiApp,
    };
    pub use crate::mailbox::{Mailbox, SendError, Sender};
    pub use crate::native::platform::shell::icon::{file_icon, FileIcon};
    pub use crate::native::platform::shell::open::{OpenError, OpenTarget};
    pub use crate::{
        auto, fr, pct, provide_theme, px, ui_builders as ui, App, AppCtx, AppTheme, Appearance,
        Application, Aqua, AquaConfig, AquaUserEvent, Axis, Backdrop, CaptionControl,
        CaptionRegion, Collection, Column, ColumnBuilder, ColumnWidth, Config, Container, Context,
        Deps, DragRegions, Element, Error, ExternalFrame, IntoView, LinuxBackdrop, List, LiveList,
        MacosBackdrop, Material, Program, ReactiveView, ReadSignal, ResolvedMaterial, Scope,
        Stored, Style, Table, Theme, ThemeHandle, Titlebar, Tracked, Typography, UiApp, UiAppError,
        Vibrancy, When, Window, WindowsBackdrop, WriteSignal,
    };
    pub use aqua_core::image::*;
    pub use aqua_core::scene::{SnapshotTransition, TextColorMap, TextRasterMode};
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
        A11yAction, A11yActionRequest, A11yNode, AquaWindowId, BadgeError, DisplayInfo,
        FrameReason, MaterialCapability, ObservedWindowState, TaskbarBadge, WindowEvent,
        WindowMaterial, WindowOptions, WindowRequest,
    };
    pub use aqua_protocol::{Instant, RuntimeInput, RuntimeOutput};
    pub use aqua_reactive::{FlushReport, Runtime as ReactiveRuntime};
    pub use aqua_runtime::Scheduler;
    pub use aqua_scene::Scene;
    pub use aqua_shell::notifications::{
        AppIdentity, Notification, NotificationAction, NotificationError, NotificationResponse,
    };
    pub use aqua_shell::picker::{DialogCapability, DialogRequest, FileFilter};
    pub use aqua_shell::services::{Clipboard, ClipboardBackend};
    #[cfg(target_os = "macos")]
    pub use aqua_shell_appkit::notifications::activation::{handle_launch, Activation, Launch};
    #[cfg(target_os = "macos")]
    pub use aqua_shell_appkit::notifications::NotificationCenter;
    #[cfg(windows)]
    pub use aqua_shell_win32::notifications::activation::{handle_launch, Activation, Launch};
    #[cfg(windows)]
    pub use aqua_shell_win32::notifications::NotificationCenter;
    pub use aqua_text::document::{
        CopySubstitution, SelectionBinding, SelectionDocument, SelectionDocumentId,
        SelectionSource, SelectionSourceError, SelectionSourceId, SourcePosition, SourceSlice,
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
}

pub use images::{
    ImageAssetBudget, ImageAssetError, ImageAssetStats, ImageAssets, ImageHandle, ImageStatus,
    ImageSubscription, ManagedUiApp,
};
