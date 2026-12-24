pub const PURE_CRATES: &[&str] = &[
    "aqua-core",
    "aqua-reactive",
    "aqua-style",
    "aqua-ui",
    "aqua-layout",
    "aqua-motion",
    "aqua-text",
    "aqua-media",
    "aqua-scene",
    "aqua-graph",
    "aqua-protocol",
    "aqua-runtime",
    "aqua-kernels",
];

pub const ADAPTER_CRATES: &[&str] = &[
    "aqua-gpu-d3d11",
    "aqua-gpu-webgpu",
    "aqua-gpu-vulkan",
    "aqua-gpu-metal",
    "aqua-gpu-ref",
    "aqua-shell",
    "aqua-shell-win32",
    "aqua-shell-wayland",
    "aqua-shell-apple",
    "aqua-shell-appkit",
    "aqua-shell-uikit",
    "aqua-ime-tsf",
    "aqua-ime-wayland",
    "aqua-ime-appkit",
    "aqua-ime-uikit",
    "aqua-a11y",
    "aqua-a11y-uia",
    "aqua-a11y-atspi",
    "aqua-a11y-ax",
    "aqua-a11y-uikit",
    "aqua-portal",
    "aqua-fonts-system",
    "aqua-shader-build",
    "aqua-shaders",
    "aqua-transport",
    "aqua-oracle-dwrite",
    "aqua-avif",
];

pub const HOST_CRATES: &[&str] = &["aqua"];

pub const VERIFY_CRATES: &[&str] = &["aqua-verify"];

pub const BANNED_EVERYWHERE: &[&str] = &[
    "wgpu",
    "wgpu-core",
    "wgpu-hal",
    "wgpu-types",
    "glyphon",
    "cosmic-text",
    "winit",
    "accesskit_winit",
    "fontdb",
    "aqua-render",
    "aqua-platform",
    "aqua-gpu-wgpu",
];

pub const BROWSER_GPU_CRATE: &str = "aqua-gpu-webgpu";

pub const BROWSER_GPU_PACKAGES: &[&str] = &["wgpu", "wgpu-core", "wgpu-hal", "wgpu-types"];

pub const UNSAFE_AUDITED_CRATES: &[&str] = &["aqua-kernels"];

pub const FORBIDDEN_ADAPTER_CRATES: &[&str] = &[
    "aqua",
    "aqua-gpu-d3d11",
    "aqua-gpu-webgpu",
    "aqua-gpu-d3d12",
    "aqua-gpu-vulkan",
    "aqua-gpu-metal",
    "aqua-gpu-ref",
    "aqua-gpu-wgpu",
    "aqua-shell",
    "aqua-shell-win32",
    "aqua-shell-wayland",
    "aqua-shell-apple",
    "aqua-shell-appkit",
    "aqua-shell-uikit",
    "aqua-ime-tsf",
    "aqua-ime-wayland",
    "aqua-ime-appkit",
    "aqua-ime-uikit",
    "aqua-a11y",
    "aqua-a11y-uia",
    "aqua-a11y-atspi",
    "aqua-a11y-ax",
    "aqua-a11y-uikit",
    "aqua-portal",
    "aqua-fonts-system",
    "aqua-shader-build",
    "aqua-shaders",
    "aqua-transport",
    "aqua-oracle-dwrite",
    "aqua-avif",
    "aqua-platform",
    "aqua-render",
    "aqua-verify",
];

pub const FORBIDDEN_EXTERNAL_CRATES: &[&str] = &[
    "windows",
    "ash",
    "objc2",
    "objc2-foundation",
    "objc2-app-kit",
    "objc2-ui-kit",
    "objc2-metal",
    "objc2-quartz-core",
    "objc2-core-foundation",
    "objc2-core-text",
    "objc2-core-graphics",
    "block2",
    "dispatch2",
    "objc2-user-notifications",
    "accesskit_macos",
    "accesskit_ios",
    "spirv-cross2",
    "winit",
    "wgpu",
    "glyphon",
    "cosmic-text",
    "fontdb",
    "wayland-client",
    "xkbcommon",
    "zbus",
];

pub const FORBIDDEN_SOURCE_TOKENS: &[&str] = &[
    "Instant::now",
    "SystemTime::now",
    "std::thread",
    "thread::",
    "std::fs",
    "fs::",
    "println!",
    "eprintln!",
    "print!",
    "eprint!",
    "dbg!",
    "stdout()",
    "stderr()",
];

pub const ALLOWED_ADAPTER_EDGES: &[(&str, &str)] = &[
    ("aqua-text", "aqua-fonts-system"),
    ("aqua-media", "aqua-avif"),
];

pub const KERNEL_CRATE: &str = "aqua-kernels";

pub const KERNEL_TWIN_FN: &str = "pub fn reference";

pub const REFERENCE_ONLY_KERNEL_USERS: &[&str] = &["aqua-gpu-ref"];

pub const ADAPTER_PORT_IMPLS: &[(&str, &str)] = &[
    ("aqua-gpu-d3d11", "GpuBackend"),
    ("aqua-gpu-vulkan", "GpuBackend"),
    ("aqua-gpu-metal", "GpuBackend"),
    ("aqua-gpu-ref", "GpuBackend"),
    ("aqua-gpu-webgpu", "GpuBackend"),
    ("aqua-ime-tsf", "ImeBackend"),
    ("aqua-ime-wayland", "ImeBackend"),
    ("aqua-ime-appkit", "ImeBackend"),
    ("aqua-ime-uikit", "ImeBackend"),
    ("aqua-transport", "RenderHost"),
    ("aqua-transport", "Lowering"),
];

pub const ADAPTER_ROOT_ITEMS: &[(&str, &[&str])] = &[
    (
        "aqua-gpu-webgpu",
        &[
            "DeviceEvent",
            "SubmissionWaker",
            "Submissions",
            "Blending",
            "WebGpu",
        ],
    ),
    (
        "aqua-avif",
        &[
            "decode",
            "dimensions",
            "sequence",
            "AvifError",
            "Cicp",
            "Color",
            "Loops",
            "Rgba",
            "Samples",
        ],
    ),
    (
        "aqua-gpu-d3d11",
        &[
            "hal",
            "half",
            "ledger",
            "lifetimes",
            "memo",
            "stages",
            "pack",
            "pool",
            "sprite",
            "window",
            "scene",
        ],
    ),
    (
        "aqua-gpu-vulkan",
        &[
            "hal",
            "half",
            "ledger",
            "lifetimes",
            "memo",
            "pack",
            "pool",
            "sprite",
            "scene",
            "window",
        ],
    ),
    (
        "aqua-gpu-metal",
        &[
            "hal",
            "half",
            "ledger",
            "lifetimes",
            "memo",
            "pack",
            "pool",
            "sprite",
            "scene",
            "window",
        ],
    ),
    (
        "aqua-gpu-ref",
        &[
            "backend",
            "conformance",
            "erf",
            "filter",
            "frame",
            "kernels",
            "raster",
            "sample",
            "shadow",
            "sprites",
            "RefBackend",
        ],
    ),
    (
        "aqua-shell",
        &[
            "PopupPlacement",
            "fallback",
            "hardware_keys",
            "icon",
            "input",
            "notifications",
            "open",
            "picker",
            "regions",
            "services",
            "timing",
            "AppId",
            "AppIdError",
            "Chrome",
            "FileDrag",
            "Handler",
            "ShellError",
            "ShellEvent",
            "WindowKind",
            "WindowOptions",
        ],
    ),
    (
        "aqua-shell-win32",
        &[
            "capability",
            "dialog_protocol",
            "drag_out",
            "hooks",
            "icon",
            "input",
            "instance",
            "manipulation",
            "notifications",
            "occlusion",
            "open",
            "picker",
            "pointer",
            "pointer_source",
            "regions",
            "services",
            "timing",
            "wake_trace",
            "Chrome",
            "FileDrag",
            "Handler",
            "ShellError",
            "ShellEvent",
            "WindowKind",
            "WindowOptions",
            "set_message_hook",
            "add_message_hook",
            "MessageHook",
            "RawMessage",
            "clipboard",
            "dialogs",
            "local_time",
            "prefs",
            "taskbar",
            "Activation",
            "NativeHandle",
            "now",
            "pump_sent_messages",
            "quit",
            "run",
            "schedule",
            "set_waitables",
            "Waker",
            "MaterialOutcome",
            "Monitor",
            "Window",
        ],
    ),
    (
        "aqua-shell-wayland",
        &[
            "TitleMask",
            "TitleRaster",
            "capability",
            "drag_out",
            "picker",
            "regions",
            "services",
            "testing",
            "timing",
            "wake_trace",
            "Chrome",
            "FileDrag",
            "Handler",
            "ShellError",
            "ShellEvent",
            "WindowKind",
            "WindowOptions",
            "from_monotonic",
            "FrameWait",
            "Presented",
            "SurfaceGeometry",
            "SurfaceLease",
            "now",
            "open_url",
            "pump_sent_messages",
            "quit",
            "run",
            "schedule",
            "set_waitables",
            "Waker",
            "Monitor",
            "Scaling",
            "CursorRect",
            "Preedit",
            "Surrounding",
            "TextInput",
            "TextInputBatch",
            "TextInputEvent",
            "TextInputState",
            "Unsupported",
            "DialogParent",
            "Window",
        ],
    ),
    (
        "aqua-shell-appkit",
        &[
            "menu",
            "capability",
            "dialogs",
            "dock",
            "drag_out",
            "icon",
            "model",
            "notifications",
            "open",
            "picker",
            "prefs",
            "pressure",
            "regions",
            "services",
            "testing",
            "timing",
            "wake_trace",
            "Chrome",
            "FileDrag",
            "Handler",
            "ShellError",
            "ShellEvent",
            "WindowKind",
            "WindowOptions",
            "AccessHooks",
            "from_media_time",
            "now",
            "since_process_start",
            "LayerGeometry",
            "LayerLease",
            "pump_sent_messages",
            "quit",
            "run",
            "schedule",
            "Waker",
            "Monitor",
            "Insertion",
            "ScreenRect",
            "TextInputClient",
            "Utf16Range",
            "Unsupported",
            "Window",
        ],
    ),
    (
        "aqua-shell-apple",
        &[
            "marked",
            "lease",
            "looping",
            "notifications",
            "pressure",
            "wake_trace",
            "from_media_time",
            "now",
            "since_process_start",
        ],
    ),
    (
        "aqua-shell-uikit",
        &[
            "Unsupported",
            "badge",
            "capability",
            "dialogs",
            "drag_out",
            "icon",
            "model",
            "notifications",
            "open",
            "device",
            "passkeys",
            "picker",
            "prefs",
            "pressure",
            "push",
            "regions",
            "services",
            "timing",
            "wake_trace",
            "web_sign_in",
            "Chrome",
            "FileDrag",
            "Handler",
            "ShellError",
            "ShellEvent",
            "WindowKind",
            "WindowOptions",
            "AccessHooks",
            "launch",
            "from_media_time",
            "now",
            "since_process_start",
            "LayerGeometry",
            "LayerLease",
            "pump_sent_messages",
            "quit",
            "schedule",
            "Waker",
            "Monitor",
            "Deletion",
            "Insertion",
            "TextInputClient",
            "Utf16Range",
            "ViewRect",
            "Window",
        ],
    ),
    (
        "aqua-ime-tsf",
        &[
            "double",
            "keystroke",
            "model",
            "Keystrokes",
            "key_phase",
            "KeyPhase",
            "TsfError",
            "TsfIme",
        ],
    ),
    (
        "aqua-ime-wayland",
        &["model", "WaylandIme", "WaylandImeError"],
    ),
    ("aqua-ime-appkit", &["model", "AppKitIme", "AppKitImeError"]),
    ("aqua-ime-uikit", &["document", "UiKitIme", "UiKitImeError"]),
    (
        "aqua-a11y",
        &[
            "dom_action_for_click",
            "dom_inline_child_count",
            "dom_node_id",
            "dom_node_key",
            "dom_tag",
            "dom_tag_with_options",
            "parse_dom_node_key",
            "project_dom_node",
            "project_dom_node_with_options",
            "DomElementSpec",
            "DomLinkSpec",
            "DomProjectionOptions",
            "DOM_LINK_ATTRIBUTE",
            "DOM_NODE_ATTRIBUTE",
            "MANAGED_ATTRIBUTES",
            "Frame",
            "accesskit",
            "A11yBridge",
            "BridgeActionHandler",
            "BridgeActivationHandler",
            "BridgeDeactivationHandler",
            "Connection",
            "WakeFn",
            "inspect",
            "render_json",
            "render_text",
            "InspectorNode",
            "build_tree_update",
            "map_role",
            "pack_node_id",
            "unpack_node_id",
            "A11yTree",
        ],
    ),
    (
        "aqua-a11y-uia",
        &[
            "accesskit",
            "A11yBridge",
            "BridgeActionHandler",
            "BridgeActivationHandler",
            "Connection",
            "WakeFn",
            "inspect",
            "probe",
            "render_json",
            "render_text",
            "InspectorNode",
            "build_tree_update",
            "map_role",
            "pack_node_id",
            "unpack_node_id",
            "A11yTree",
            "AttachError",
            "UiaAdapter",
            "UiaRouter",
        ],
    ),
    ("aqua-a11y-atspi", &["AtspiAdapter", "Connection", "WakeFn"]),
    (
        "aqua-a11y-ax",
        &["AxAdapter", "Connection", "WakeFn", "testing"],
    ),
    (
        "aqua-a11y-uikit",
        &[
            "LinkChange",
            "LinkEvent",
            "TextLink",
            "UiAccessAdapter",
            "Connection",
            "WakeFn",
        ],
    ),
    (
        "aqua-portal",
        &[
            "instance",
            "notifications",
            "open",
            "prefs",
            "taskbar",
            "testing",
            "Bus",
            "Method",
            "PortalError",
            "Wake",
        ],
    ),
    (
        "aqua-fonts-system",
        &[
            "FontPreloadError",
            "FontconfigError",
            "DirectWriteError",
            "normalize_locale",
            "system_locale",
            "segment",
            "has_color_tables",
            "ID",
            "Style",
            "Weight",
            "Stretch",
            "Source",
            "FaceInfo",
            "Query",
            "FaceBytes",
            "FaceFingerprint",
            "FontDatabase",
            "Generic",
            "read_cache_file",
            "write_cache_file",
            "default_fallback_index_path",
            "system_font_directories",
            "weight_distance_order",
            "raster",
            "testing",
        ],
    ),
    (
        "aqua-shader-build",
        &[
            "Target",
            "Stage",
            "BuildError",
            "CompiledEntry",
            "compile_wgsl",
            "compile_file",
            "compile_asset",
            "compile_dir",
        ],
    ),
    (
        "aqua-shaders",
        &[
            "Stage",
            "Blob",
            "find_dxbc",
            "find_spirv",
            "find_msl",
            "find_wgsl",
            "compiled",
        ],
    ),
    (
        "aqua-oracle-dwrite",
        &[
            "BlendParams",
            "Canvas",
            "ColorCanvas",
            "FontSource",
            "GlyphRunSpec",
            "Oracle",
            "OracleError",
            "RenderMode",
            "ShapedGlyph",
            "StrikeImage",
            "SystemRendering",
        ],
    ),
    (
        "aqua-transport",
        &[
            "Breathing",
            "Clock",
            "FrameRecord",
            "GeometryLowering",
            "GpuRenderHost",
            "HostConfig",
            "HostCounters",
            "IDLE_TRIM_AFTER",
            "Inspector",
            "InspectorError",
            "InspectorServer",
            "InspectorSnapshot",
            "LayerKey",
            "LayerMotion",
            "LowerContext",
            "Lowered",
            "Lowering",
            "MonotonicClock",
            "MotionLayer",
            "Notify",
            "Receiver",
            "RecvError",
            "RenderHost",
            "RenderThread",
            "SendError",
            "Sender",
            "SharedClock",
            "SurfaceKind",
            "TrimAction",
            "TrimInput",
            "TrimPolicy",
            "TrimRequest",
            "VISIBLE_IDLE_TRIM_AFTER",
            "channel",
            "channel_with_notify",
            "gpu_host",
            "inspector",
            "lower",
            "lower_items",
            "ring",
            "spawn_render_thread",
            "spawn_render_thread_with",
            "stats_json",
            "thread",
            "tree_json",
            "trim",
        ],
    ),
];

pub fn root_public_items(source: &str) -> Vec<String> {
    let code = crate::lint::blank_comments_and_strings(source);
    let mut items = Vec::new();
    let mut statement = String::new();
    for line in code.lines() {
        match (statement.is_empty(), line.starts_with("pub ")) {
            (true, false) => {}
            (true, true) if line.starts_with("pub use ") && !line.contains(';') => {
                statement.push_str(line);
            }
            (true, true) => items.extend(public_names(line)),
            (false, _) => {
                statement.push(' ');
                statement.push_str(line.trim());
                if line.contains(';') {
                    items.extend(public_names(&statement));
                    statement.clear();
                }
            }
        }
    }
    items
}

fn public_names(statement: &str) -> Vec<String> {
    let body = statement.trim_start_matches("pub ").trim();
    match body.strip_prefix("use ") {
        Some(path) => use_leaves(path.trim_end_matches(';')),
        None => {
            let mut words = body.split_whitespace().skip_while(|word| {
                matches!(*word, "unsafe" | "const" | "async" | "extern") && body.contains("fn ")
            });
            match words.next() {
                Some("mod" | "struct" | "enum" | "fn" | "trait" | "const" | "type" | "static") => {
                    words
                        .next()
                        .map(|name| {
                            name.chars()
                                .take_while(|c| c.is_alphanumeric() || *c == '_')
                                .collect::<String>()
                        })
                        .into_iter()
                        .collect()
                }
                _ => Vec::new(),
            }
        }
    }
}

fn use_leaves(path: &str) -> Vec<String> {
    match path.split_once('{') {
        Some((_, group)) => group
            .trim_end_matches('}')
            .split(',')
            .map(str::trim)
            .filter(|leaf| !leaf.is_empty())
            .map(leaf_name)
            .collect(),
        None => vec![leaf_name(path.trim())],
    }
}

fn leaf_name(leaf: &str) -> String {
    leaf.rsplit(" as ")
        .next()
        .unwrap_or(leaf)
        .rsplit("::")
        .next()
        .unwrap_or(leaf)
        .trim()
        .to_string()
}

pub const TEST_SESSION_DEAD_ENDS: &[(&str, &str)] = &[
    (
        "DBUS_SESSION_BUS_ADDRESS",
        "unix:path=/nonexistent/aqua-tests-have-no-session-bus",
    ),
    (
        "AT_SPI_BUS_ADDRESS",
        "unix:path=/nonexistent/aqua-tests-have-no-accessibility-bus",
    ),
    (
        "XDG_RUNTIME_DIR",
        "/nonexistent/aqua-tests-have-no-runtime-dir",
    ),
    ("WAYLAND_DISPLAY", "aqua-tests-have-no-display"),
    ("DISPLAY", ""),
    ("AQUA_MAC_PASTEBOARD", "org.aqua.tests.pasteboard"),
];

pub const REAL_SESSION_TOKENS: &[&str] = &["/mnt/wslg", "/run/user", "wayland-0"];

pub const SESSION_ESCAPE_TOKENS: &[&str] = &[
    "env_clear(",
    "env_remove(\"DBUS_SESSION_BUS_ADDRESS\")",
    "env_remove(\"XDG_RUNTIME_DIR\")",
    "remove_var(\"DBUS_SESSION_BUS_ADDRESS\")",
    "remove_var(\"XDG_RUNTIME_DIR\")",
    "env_remove(\"AQUA_MAC_PASTEBOARD\")",
    "remove_var(\"AQUA_MAC_PASTEBOARD\")",
    "env_remove(PASTEBOARD_VARIABLE)",
    "remove_var(PASTEBOARD_VARIABLE)",
];

pub const GENERAL_PASTEBOARD_TOKENS: &[&str] = &["generalPasteboard", "PasteboardName::General"];
