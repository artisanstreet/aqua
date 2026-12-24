fn main() {
    #[cfg(target_os = "linux")]
    linux::main();
    #[cfg(not(target_os = "linux"))]
    eprintln!("atspi: skipped; requires Linux");
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashMap;
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::{channel, Receiver};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use aqua_a11y_atspi::{AtspiAdapter, Connection};
    use aqua_core::{NodeId, Point, RawId, Rect, Role, SemanticNode};
    use aqua_portal::testing::{find_binary, scratch_dir, unavailable, PrivateBus};
    use aqua_protocol::{
        A11yAction, A11yActionData, A11yNode, A11yRunContent, A11yText, A11yTextRun,
        AccessTreeUpdate,
    };
    use futures_lite::{future, StreamExt};
    use zbus::message::Message;
    use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};
    use zbus::{MatchRule, MessageStream};

    const CHILD: &str = "AQUA_ATSPI_TEST_CHILD";
    const WAIT: Duration = Duration::from_secs(10);
    const REGISTRY: &str = "org.a11y.atspi.Registry";
    const ROOT: &str = "/org/a11y/atspi/accessible/root";
    const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
    const FRAME: u32 = 23;
    const PUSH_BUTTON: u32 = 43;
    const ENTRY: u32 = 79;
    const HEADING: u32 = 83;
    const DIALOG: u32 = 16;
    const COLLAPSED: u32 = 5;
    const EXPANDABLE: u32 = 9;
    const EXPANDED: u32 = 10;
    const MULTI_LINE: u32 = 17;
    const SINGLE_LINE: u32 = 26;
    const COMPONENT: &str = "org.a11y.atspi.Component";
    const SCREEN_COORDINATES: u32 = 0;
    const WINDOW_COORDINATES: u32 = 1;
    const LAUNCHER_PATHS: &[&str] = &[
        "/usr/libexec/at-spi-bus-launcher",
        "/usr/lib/at-spi2-core/at-spi-bus-launcher",
    ];

    pub fn main() {
        match std::env::var_os(CHILD) {
            Some(_) => child(),
            None => parent(),
        }
    }

    struct Launcher(Child);

    impl Drop for Launcher {
        fn drop(&mut self) {
            if let Some(group) = rustix::process::Pid::from_raw(self.0.id() as i32) {
                let _ = rustix::process::kill_process_group(group, rustix::process::Signal::TERM);
            }
            let _ = self.0.wait();
        }
    }

    fn launcher_binary() -> Option<std::path::PathBuf> {
        std::env::var_os("AQUA_ATSPI_BUS_LAUNCHER")
            .map(std::path::PathBuf::from)
            .filter(|path| path.is_file())
            .or_else(|| find_binary("at-spi-bus-launcher", LAUNCHER_PATHS))
    }

    fn isolated(command: &mut Command, bus: &PrivateBus, runtime: &std::path::Path) {
        command
            .env("DBUS_SESSION_BUS_ADDRESS", bus.address())
            .env("XDG_RUNTIME_DIR", runtime)
            .env("GSETTINGS_BACKEND", "memory")
            .env_remove("AT_SPI_BUS_ADDRESS")
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY");
    }

    fn parent() {
        if !run_isolated() {
            eprintln!("atspi: FAILED");
            std::process::exit(1);
        }
    }

    fn run_isolated() -> bool {
        let Some(bus) = PrivateBus::start() else {
            return true;
        };
        let Some(binary) = launcher_binary() else {
            let _: Option<()> = unavailable(
                "SKIP-NO-ATSPI: at-spi-bus-launcher was not found (nix-shell nix/linux.nix provides it; AQUA_ATSPI_BUS_LAUNCHER overrides)".into(),
            );
            return true;
        };
        let runtime = scratch_dir("atspi").expect("a private runtime directory");
        let mut command = Command::new(&binary);
        command
            .arg("--launch-immediately")
            .env_remove("LD_LIBRARY_PATH")
            .stdin(Stdio::null())
            .process_group(0);
        isolated(&mut command, &bus, &runtime);
        let launcher = Launcher(
            command
                .spawn()
                .unwrap_or_else(|error| panic!("{} did not start: {error}", binary.display())),
        );
        bus.wait_for_name("org.a11y.Bus", WAIT)
            .expect("at-spi-bus-launcher registers org.a11y.Bus");
        let mut tests = Command::new(std::env::current_exe().expect("the test binary path"));
        tests.args(std::env::args_os().skip(1)).env(CHILD, "1");
        isolated(&mut tests, &bus, &runtime);
        let status = tests.status().expect("the test child runs");
        drop(launcher);
        let _ = std::fs::remove_dir_all(&runtime);
        status.success()
    }

    type Object = (String, OwnedObjectPath);
    type Case = (&'static str, fn(&Client));

    struct Client {
        session: zbus::Connection,
        a11y: zbus::Connection,
    }

    fn bounded<T>(what: &str, work: impl std::future::Future<Output = T>) -> T {
        zbus::block_on(future::or(async { Some(work.await) }, async {
            async_io::Timer::after(WAIT).await;
            None
        }))
        .unwrap_or_else(|| panic!("{what} did not answer within {WAIT:?}"))
    }

    fn object(destination: &str, path: &str) -> Object {
        (
            destination.to_owned(),
            OwnedObjectPath::try_from(path).expect("valid object path"),
        )
    }

    impl Client {
        fn connect() -> Client {
            bounded("connecting to the accessibility bus", async {
                let session = zbus::connection::Builder::session()
                    .expect("a session bus address")
                    .build()
                    .await
                    .expect("the private session bus");
                let reply = session
                    .call_method(
                        Some("org.a11y.Bus"),
                        "/org/a11y/bus",
                        Some("org.a11y.Bus"),
                        "GetAddress",
                        &(),
                    )
                    .await
                    .expect("org.a11y.Bus.GetAddress");
                let address: String = reply.body().deserialize().expect("an address");
                let a11y = zbus::connection::Builder::address(address.as_str())
                    .expect("a valid accessibility bus address")
                    .build()
                    .await
                    .expect("the accessibility bus");
                Client { session, a11y }
            })
        }

        fn call<B, R>(&self, target: &Object, interface: &str, member: &str, body: &B) -> R
        where
            B: serde::Serialize + zbus::zvariant::DynamicType,
            R: for<'d> serde::Deserialize<'d> + zbus::zvariant::Type,
        {
            bounded(
                &format!("{interface}.{member} on {target:?}"),
                self.a11y.call_method(
                    Some(target.0.as_str()),
                    target.1.as_str(),
                    Some(interface),
                    member,
                    body,
                ),
            )
            .unwrap_or_else(|error| panic!("{interface}.{member} on {target:?}: {error}"))
            .body()
            .deserialize()
            .unwrap_or_else(|error| panic!("{interface}.{member} reply: {error}"))
        }

        fn property(&self, target: &Object, interface: &str, name: &str) -> OwnedValue {
            self.call(
                target,
                "org.freedesktop.DBus.Properties",
                "Get",
                &(interface, name),
            )
        }

        fn name(&self, target: &Object) -> String {
            String::try_from(self.property(target, ACCESSIBLE, "Name")).expect("a string name")
        }

        fn role(&self, target: &Object) -> u32 {
            self.call(target, ACCESSIBLE, "GetRole", &())
        }

        fn interfaces(&self, target: &Object) -> Vec<String> {
            self.call(target, ACCESSIBLE, "GetInterfaces", &())
        }

        fn children(&self, target: &Object) -> Vec<Object> {
            self.call(target, ACCESSIBLE, "GetChildren", &())
        }

        fn applications(&self) -> Vec<String> {
            self.children(&object(REGISTRY, ROOT))
                .iter()
                .map(|app| self.name(app))
                .collect()
        }

        fn application(&self) -> Object {
            let name = executable_name();
            self.children(&object(REGISTRY, ROOT))
                .into_iter()
                .find(|app| self.name(app) == name)
                .unwrap_or_else(|| panic!("{name} is registered with the AT-SPI registry"))
        }

        fn window(&self, name: &str) -> Object {
            self.children(&self.application())
                .into_iter()
                .find(|window| self.name(window) == name)
                .unwrap_or_else(|| panic!("the application exposes the window {name:?}"))
        }

        fn descendant(&self, under: &Object, name: &str) -> Object {
            let mut pending = self.children(under);
            while let Some(candidate) = pending.pop() {
                if self.name(&candidate) == name {
                    return candidate;
                }
                pending.extend(self.children(&candidate));
            }
            panic!("no accessible named {name:?} under {under:?}")
        }

        fn enable(&self, enabled: bool) {
            bounded(
                "setting org.a11y.Status.IsEnabled",
                self.session.call_method(
                    Some("org.a11y.Bus"),
                    "/org/a11y/bus",
                    Some("org.freedesktop.DBus.Properties"),
                    "Set",
                    &("org.a11y.Status", "IsEnabled", Value::from(enabled)),
                ),
            )
            .expect("org.a11y.Status.IsEnabled is writable");
        }

        fn listen(&self, interface: &str, member: &str) -> MessageStream {
            let rule = MatchRule::builder()
                .msg_type(zbus::message::Type::Signal)
                .interface(interface.to_owned())
                .and_then(|rule| rule.member(member.to_owned()))
                .expect("a valid match rule")
                .build();
            zbus::block_on(MessageStream::for_match_rule(rule, &self.a11y, None))
                .expect("the accessibility bus accepts the match rule")
        }
    }

    fn executable_name() -> String {
        std::env::current_exe()
            .ok()
            .and_then(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .expect("the test binary has a file name")
    }

    fn wait_for(stream: &mut MessageStream, what: &str, accept: impl Fn(&Message) -> bool) {
        let found = zbus::block_on(future::or(
            async {
                while let Some(Ok(message)) = stream.next().await {
                    if accept(&message) {
                        return true;
                    }
                }
                false
            },
            async {
                async_io::Timer::after(WAIT).await;
                false
            },
        ));
        assert!(found, "a screen reader sees {what} within {WAIT:?}");
    }

    fn signal_kind(message: &Message) -> String {
        message
            .body()
            .deserialize::<(String, i32, i32, OwnedValue, HashMap<String, OwnedValue>)>()
            .map(|(kind, ..)| kind)
            .unwrap_or_default()
    }

    fn signal_path(message: &Message) -> String {
        message
            .header()
            .path()
            .map(|path| path.as_str().to_owned())
            .unwrap_or_default()
    }

    struct Attached {
        adapter: AtspiAdapter,
        wakes: Arc<AtomicUsize>,
        woken: Receiver<()>,
    }

    impl Attached {
        fn new() -> Attached {
            let wakes = Arc::new(AtomicUsize::new(0));
            let (sender, woken) = channel();
            let sender = Mutex::new(sender);
            let counter = wakes.clone();
            let adapter = AtspiAdapter::attach(Arc::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
                let _ = sender.lock().unwrap().send(());
            }));
            Attached {
                adapter,
                wakes,
                woken,
            }
        }

        fn woken(&self, what: &str) {
            self.woken
                .recv_timeout(WAIT)
                .unwrap_or_else(|_| panic!("the adapter wakes the loop when {what}"));
        }

        fn wakes(&self) -> usize {
            self.wakes.load(Ordering::SeqCst)
        }

        fn publish(&mut self, client: &Client, update: &AccessTreeUpdate) {
            let mut added = client.listen("org.a11y.atspi.Event.Object", "ChildrenChanged");
            self.adapter.apply(update);
            wait_for(&mut added, "the window being added", window_added);
        }
    }

    fn window_added(message: &Message) -> bool {
        signal_path(message) == ROOT && signal_kind(message).starts_with("add")
    }

    fn id(index: u32) -> NodeId {
        NodeId::from_raw(RawId {
            index,
            generation: 1,
        })
    }

    fn bounds(y: f32) -> Rect {
        Rect {
            x: 10.0,
            y,
            w: 160.0,
            h: 24.0,
        }
    }

    fn node(index: u32, role: Role, label: &str, children: Vec<NodeId>) -> A11yNode {
        let mut semantic = SemanticNode::new(id(index), role);
        semantic.label = label.to_owned();
        semantic.children = children.clone();
        semantic.bounds = Some(bounds(index as f32 * 30.0));
        A11yNode {
            text: None,
            semantic,
            bounds: Some(bounds(index as f32 * 30.0)),
            scroll: Point::ZERO,
            children,
        }
    }

    fn window(title: &str, status: &str) -> AccessTreeUpdate {
        AccessTreeUpdate {
            root: id(0),
            focus: id(0),
            nodes: vec![
                node(0, Role::Group, title, vec![id(1), id(2)]),
                node(1, Role::Button, "Save", vec![]),
                node(2, Role::Text, status, vec![]),
            ],
        }
    }

    fn editor(title: &str, text: &str, caret: usize) -> AccessTreeUpdate {
        let mut field = node(1, Role::TextField, "Message", vec![]);
        field.semantic.focusable = true;
        field.text = Some(A11yText {
            runs: vec![A11yTextRun {
                bounds: bounds(30.0),
                content: A11yRunContent {
                    text: text.to_owned(),
                    byte_start: 0,
                    character_lengths: vec![1; text.len()],
                    word_starts: vec![0, 6],
                    character_positions: (0..text.len()).map(|index| index as f32 * 8.0).collect(),
                    character_widths: vec![8.0; text.len()],
                    rtl: false,
                }
                .into(),
            }],
            selection: Some((caret, caret)),
            selection_enabled: true,
            links: vec![],
        });
        AccessTreeUpdate {
            root: id(0),
            focus: id(1),
            nodes: vec![node(0, Role::Group, title, vec![id(1)]), field],
        }
    }

    fn the_tree_is_published_only_after_an_assistive_client_connects(client: &Client) {
        let mut attached = Attached::new();
        let update = window("Gate", "Idle");
        attached.adapter.apply(&update);
        assert_eq!(attached.adapter.connection(), Connection::Dormant);
        assert_eq!(attached.adapter.epoch(), 0);
        assert!(!client.applications().contains(&executable_name()));

        let mut added = client.listen("org.a11y.atspi.Event.Object", "ChildrenChanged");
        client.enable(true);
        attached.woken("an assistive client connects");
        assert_eq!(attached.adapter.connection(), Connection::Connected);
        assert_eq!(attached.adapter.epoch(), 1);
        wait_for(&mut added, "the window it last published", window_added);
        assert_eq!(client.role(&client.window("Gate")), FRAME);
        attached.adapter.apply(&update);
        assert_eq!(attached.wakes(), 1);
    }

    fn a_button_is_exposed_with_its_name_and_push_button_role(client: &Client) {
        let mut attached = Attached::new();
        attached.woken("it attaches while a client is connected");
        attached.publish(client, &window("Buttons", "Idle"));
        let button = client.descendant(&client.window("Buttons"), "Save");
        assert_eq!(client.role(&button), PUSH_BUTTON);
        assert!(client
            .interfaces(&button)
            .contains(&"org.a11y.atspi.Action".to_owned()));
        let action: String = client.call(&button, "org.a11y.atspi.Action", "GetName", &(0i32,));
        assert_eq!(action, "click");
        assert_eq!(attached.wakes(), 1);
    }

    fn invoking_the_default_action_presses_the_button(client: &Client) {
        let mut attached = Attached::new();
        attached.woken("it attaches while a client is connected");
        attached.publish(client, &window("Presses", "Idle"));
        let window_object = client.window("Presses");
        let button = client.descendant(&window_object, "Save");
        let invoked: bool = client.call(&button, "org.a11y.atspi.Action", "DoAction", &(0i32,));
        assert!(invoked);
        attached.woken("a screen reader invokes an action");
        let actions = attached.adapter.drain_actions();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].node, id(1));
        assert_eq!(actions[0].action, A11yAction::Press);
        assert_eq!(actions[0].data, A11yActionData::None);

        let mut renamed = client.listen("org.a11y.atspi.Event.Object", "PropertyChange");
        attached.adapter.apply(&window("Presses", "Saved"));
        wait_for(&mut renamed, "the status text change", |message| {
            signal_kind(message) == "accessible-name"
        });
        client.descendant(&window_object, "Saved");
        assert_eq!(attached.wakes(), 2);
    }

    fn actions_open_menus_toggle_disclosures_and_scroll_only_supported_axes(client: &Client) {
        let mut attached = Attached::new();
        attached.woken("it attaches while a client is connected");
        let mut update = window("Actions", "Directions");
        update.nodes[1].semantic.context_menu = true;
        update.nodes[2].semantic.role = Role::ScrollRegion;
        update.nodes[2].semantic.scroll = Some(aqua_core::ScrollSemantics {
            x: 0.0,
            y: 50.0,
            x_max: 0.0,
            y_max: 600.0,
        });
        update.nodes[0].semantic.children.extend([id(3), id(4)]);
        update.nodes[0].children.extend([id(3), id(4)]);
        let mut disclosure = node(3, Role::TreeItem, "Details", vec![]);
        disclosure.semantic.expanded = Some(false);
        update.nodes.push(disclosure);
        let mut menu = node(4, Role::Text, "Name", vec![]);
        menu.semantic.context_menu = true;
        update.nodes.push(menu);
        attached.publish(client, &update);
        let window = client.window("Actions");
        let interface = "org.a11y.atspi.Action";
        for (index, label, actions, chosen, action) in [
            (
                1,
                "Save",
                &["click", "show-context-menu"][..],
                1i32,
                A11yAction::ShowContextMenu,
            ),
            (
                2,
                "Directions",
                &["scroll-up", "scroll-down"][..],
                1,
                A11yAction::Scroll(aqua_protocol::A11yScroll::Down),
            ),
            (
                3,
                "Details",
                &["click", "expand"][..],
                1,
                A11yAction::Expand,
            ),
            (
                4,
                "Name",
                &["show-context-menu"][..],
                0,
                A11yAction::ShowContextMenu,
            ),
        ] {
            let source = client.descendant(&window, label);
            let available: Vec<(String, String, String)> =
                client.call(&source, interface, "GetActions", &());
            assert_eq!(
                available.iter().map(|a| a.0.as_str()).collect::<Vec<_>>(),
                actions
            );
            let name: String = client.call(&source, interface, "GetName", &chosen);
            assert_eq!(name, actions[chosen as usize]);
            for bad in [-1, actions.len() as i32] {
                let invalid: bool = client.call(&source, interface, "DoAction", &bad);
                assert!(!invalid);
            }
            let invoked: bool = client.call(&source, interface, "DoAction", &chosen);
            assert!(invoked);
            attached.woken(label);
            let requests = attached.adapter.drain_actions();
            assert_eq!(requests.len(), 1);
            assert_eq!(requests[0].node, id(index));
            assert_eq!(requests[0].action, action);
        }
        let mut changed = client.listen("org.a11y.atspi.Event.Object", "StateChanged");
        update.nodes[3].semantic.expanded = Some(true);
        attached.adapter.apply(&update);
        wait_for(&mut changed, "the disclosure opening", |message| {
            signal_kind(message) == "expanded"
        });
        let disclosure = client.descendant(&window, "Details");
        let name: String = client.call(&disclosure, interface, "GetName", &1i32);
        assert_eq!(name, "collapse");
        let invoked: bool = client.call(&disclosure, interface, "DoAction", &1i32);
        assert!(invoked);
        attached.woken("closing the disclosure");
        let requests = attached.adapter.drain_actions();
        assert_eq!(requests[0].action, A11yAction::Collapse);
    }

    fn editable_text_exposes_its_value_and_caret(client: &Client) {
        let mut attached = Attached::new();
        attached.woken("it attaches while a client is connected");
        attached.publish(client, &editor("Compose", "hello world", 5));
        let field = client.descendant(&client.window("Compose"), "Message");
        assert_eq!(client.role(&field), ENTRY);
        let text: String = client.call(&field, "org.a11y.atspi.Text", "GetText", &(0i32, -1i32));
        assert_eq!(text, "hello world");
        let caret =
            i32::try_from(client.property(&field, "org.a11y.atspi.Text", "CaretOffset")).unwrap();
        assert_eq!(caret, 5);
    }

    fn window_focus_changes_raise_focus_events(client: &Client) {
        let mut attached = Attached::new();
        attached.woken("it attaches while a client is connected");
        attached.publish(client, &window("Focus", "Idle"));
        let path = client.window("Focus").1.as_str().to_owned();
        let mut activated = client.listen("org.a11y.atspi.Event.Window", "Activate");
        attached.adapter.focus(true);
        wait_for(&mut activated, "the window activating", |message| {
            signal_path(message) == path
        });
        let mut deactivated = client.listen("org.a11y.atspi.Event.Window", "Deactivate");
        attached.adapter.focus(false);
        wait_for(&mut deactivated, "the window deactivating", |message| {
            signal_path(message) == path
        });
    }

    fn a_returning_screen_reader_gets_the_full_tree_under_a_new_epoch(client: &Client) {
        let mut attached = Attached::new();
        attached.woken("it attaches while a client is connected");
        let update = window("Return", "Idle");
        attached.publish(client, &update);
        let epoch = attached.adapter.epoch();

        client.enable(false);
        attached.woken("the assistive client leaves");
        assert_eq!(attached.adapter.connection(), Connection::Dormant);
        let mut added = client.listen("org.a11y.atspi.Event.Object", "ChildrenChanged");
        client.enable(true);
        attached.woken("the assistive client returns");
        assert_eq!(attached.adapter.connection(), Connection::Connected);
        assert_eq!(attached.adapter.epoch(), epoch + 1);
        wait_for(&mut added, "the window it had before leaving", window_added);
        client.descendant(&client.window("Return"), "Save");
        attached.adapter.apply(&update);
        assert_eq!(attached.wakes(), 3);
    }

    fn a_title_change_reaches_the_screen_reader_while_the_tree_is_unchanged(client: &Client) {
        let mut attached = Attached::new();
        attached.woken("it attaches while a client is connected");
        attached.adapter.set_window_name("Draft");
        attached.publish(client, &window("", "Idle"));
        let path = client.window("Draft").1.as_str().to_owned();
        let mut renamed = client.listen("org.a11y.atspi.Event.Object", "PropertyChange");
        attached.adapter.set_window_name("Draft edited");
        wait_for(&mut renamed, "the window title change", |message| {
            signal_path(message) == path && signal_kind(message) == "accessible-name"
        });
        assert_eq!(
            client.name(&client.window("Draft edited")).as_str(),
            "Draft edited"
        );
    }

    fn the_app_root_keeps_its_own_role_inside_the_window_frame(client: &Client) {
        let mut attached = Attached::new();
        attached.woken("it attaches while a client is connected");
        attached.adapter.set_window_name("Preferences");
        let mut update = window("General", "Idle");
        update.nodes[0].semantic.role = Role::Dialog;
        attached.publish(client, &update);
        let frame = client.window("Preferences");
        assert_eq!(client.role(&frame), FRAME);
        let content = client.children(&frame);
        assert_eq!(content.len(), 1);
        assert_eq!(client.role(&content[0]), DIALOG);
        assert_eq!(client.name(&content[0]), "General");
    }

    fn the_window_frame_spans_the_app_and_finds_controls_under_a_point(client: &Client) {
        let mut attached = Attached::new();
        attached.woken("it attaches while a client is connected");
        attached.adapter.set_window_name("Canvas");
        let mut update = window("Board", "Idle");
        let surface = Rect {
            x: 0.0,
            y: 0.0,
            w: 400.0,
            h: 300.0,
        };
        update.nodes[0].bounds = Some(surface);
        update.nodes[0].semantic.bounds = Some(surface);
        attached.publish(client, &update);
        let frame = client.window("Canvas");
        for coordinates in [WINDOW_COORDINATES, SCREEN_COORDINATES] {
            let extents: (i32, i32, i32, i32) =
                client.call(&frame, COMPONENT, "GetExtents", &(coordinates,));
            assert_eq!(extents, (0, 0, 400, 300));
        }
        let target: Object = client.call(
            &frame,
            COMPONENT,
            "GetAccessibleAtPoint",
            &(90i32, 42i32, WINDOW_COORDINATES),
        );
        assert_eq!(client.name(&target), "Save");
        assert_eq!(client.role(&target), PUSH_BUTTON);
    }

    fn state_bits(client: &Client, target: &Object) -> u64 {
        let words: Vec<u32> = client.call(target, ACCESSIBLE, "GetState", &());
        words.iter().enumerate().fold(0, |bits, (index, word)| {
            bits | (u64::from(*word) << (32 * index))
        })
    }

    fn a_multiline_editor_is_announced_as_multi_line_and_a_field_as_single_line(client: &Client) {
        for (title, multiline) in [("Notes", true), ("Subject", false)] {
            let mut attached = Attached::new();
            attached.woken("it attaches while a client is connected");
            let mut update = editor(title, "first\nsecond", 0);
            if multiline {
                update.nodes[1].semantic.role = Role::TextArea;
            }
            attached.publish(client, &update);
            let field = client.descendant(&client.window(title), "Message");
            let bits = state_bits(client, &field);
            assert_eq!(bits & (1 << MULTI_LINE) != 0, multiline);
            assert_eq!(bits & (1 << SINGLE_LINE) != 0, !multiline);
        }
    }

    fn a_disclosure_reports_collapsed_and_then_expanded(client: &Client) {
        let mut attached = Attached::new();
        attached.woken("it attaches while a client is connected");
        let mut update = window("Outline", "Idle");
        update.nodes[1].semantic.role = Role::TreeItem;
        update.nodes[1].semantic.label = "Folder".into();
        update.nodes[1].semantic.expanded = Some(false);
        attached.publish(client, &update);
        let folder = client.descendant(&client.window("Outline"), "Folder");
        let bits = state_bits(client, &folder);
        assert_ne!(bits & (1 << EXPANDABLE), 0);
        assert_ne!(bits & (1 << COLLAPSED), 0);
        assert_eq!(bits & (1 << EXPANDED), 0);

        let mut changed = client.listen("org.a11y.atspi.Event.Object", "StateChanged");
        update.nodes[1].semantic.expanded = Some(true);
        attached.adapter.apply(&update);
        wait_for(&mut changed, "the folder expanding", |message| {
            signal_kind(message) == "expanded"
        });
        let bits = state_bits(client, &folder);
        assert_ne!(bits & (1 << EXPANDED), 0);
        assert_eq!(bits & (1 << COLLAPSED), 0);
    }

    fn a_heading_reports_its_declared_level(client: &Client) {
        let mut attached = Attached::new();
        attached.woken("it attaches while a client is connected");
        let mut update = window("Headings", "Inbox");
        update.nodes[2].semantic.role = Role::Heading(2);
        update.nodes[2].semantic.level = Some(2);
        attached.publish(client, &update);
        let heading = client.descendant(&client.window("Headings"), "Inbox");
        assert_eq!(client.role(&heading), HEADING);
        let attributes: HashMap<String, String> =
            client.call(&heading, ACCESSIBLE, "GetAttributes", &());
        assert_eq!(attributes.get("level").map(String::as_str), Some("2"));
    }

    fn navigating_virtual_table_cells_reports_logical_indexes_and_headers(client: &Client) {
        let mut attached = Attached::new();
        attached.woken("it attaches while a client is connected");
        let mut update = AccessTreeUpdate {
            root: id(0),
            focus: id(0),
            nodes: vec![
                node(0, Role::Group, "Directory", vec![id(1)]),
                node(1, Role::Table, "People", vec![id(2), id(3), id(7)]),
                node(2, Role::ColumnHeader, "Family name", vec![]),
                node(3, Role::ScrollRegion, "Visible rows", vec![id(4)]),
                node(4, Role::Row, "Person", vec![id(5), id(6)]),
                node(5, Role::Cell, "Ada", vec![]),
                node(6, Role::Cell, "Lovelace", vec![]),
                node(7, Role::ScrollRegion, "Clipped rows", vec![id(8)]),
                node(8, Role::Row, "Off screen", vec![id(9)]),
                node(9, Role::Cell, "Unreachable", vec![]),
            ],
        };
        for (index, row_index, column_index) in [
            (1, None, None),
            (2, None, Some(1)),
            (4, Some(7), None),
            (5, Some(7), Some(0)),
            (6, Some(7), Some(1)),
            (8, Some(33), None),
            (9, Some(33), Some(1)),
        ] {
            update.nodes[index].semantic.collection = Some(aqua_core::CollectionSemantics {
                row_count: Some(42),
                column_count: Some(2),
                row_index,
                column_index,
                ..Default::default()
            });
        }
        let visible = Rect {
            h: 110.0,
            ..bounds(90.0)
        };
        update.nodes[3].bounds = Some(visible);
        update.nodes[3].semantic.bounds = Some(visible);
        update.nodes[4].semantic.selected = true;
        attached.publish(client, &update);
        let table = client.descendant(&client.window("Directory"), "People");
        let grid = "org.a11y.atspi.Table";
        let item = "org.a11y.atspi.TableCell";
        assert!(client.interfaces(&table).iter().any(|i| i == grid));
        assert_eq!(
            i32::try_from(client.property(&table, grid, "NRows")).unwrap(),
            42
        );
        assert_eq!(
            i32::try_from(client.property(&table, grid, "NColumns")).unwrap(),
            2
        );
        let cell: Object = client.call(&table, grid, "GetAccessibleAt", &(7i32, 1i32));
        assert_eq!(client.name(&cell), "Lovelace");
        assert!(client.interfaces(&cell).iter().any(|i| i == item));
        let position: (i32, i32) = client.property(&cell, item, "Position").try_into().unwrap();
        assert_eq!(position, (7, 1));
        let parent: Object = client.property(&cell, item, "Table").try_into().unwrap();
        assert_eq!(parent, table);
        let index: i32 = client.call(&table, grid, "GetIndexAt", &(7i32, 1i32));
        assert_eq!(index, 15);
        let extents: (bool, i32, i32, i32, i32, bool) =
            client.call(&table, grid, "GetRowColumnExtentsAtIndex", &index);
        assert_eq!(extents, (true, 7, 1, 1, 1, true));
        let selected: Vec<i32> = client.call(&table, grid, "GetSelectedRows", &());
        assert_eq!(selected, [7]);
        let header: Object = client.call(&table, grid, "GetColumnHeader", &1i32);
        let headers: Vec<Object> = client.call(&cell, item, "GetColumnHeaderCells", &());
        assert_eq!(client.name(&header), "Family name");
        assert_eq!(headers, [header]);
        for coordinate in [(-1i32, 1i32), (7, 2), (0, 1), (33, 1), (42, 1)] {
            let missing: Object = client.call(&table, grid, "GetAccessibleAt", &coordinate);
            assert_eq!(missing.1.as_str(), "/org/a11y/atspi/null");
        }
    }

    fn an_assistive_client_can_replay_a_reordered_list_without_refetching_the_tree(
        client: &Client,
    ) {
        let mut attached = Attached::new();
        attached.woken("it attaches while a client is connected");
        let mut update = window("Order", "Initial");
        update.nodes[0].semantic.role = Role::List;
        attached.publish(client, &update);
        let list = client.children(&client.window("Order")).remove(0);
        let original = client.children(&list);
        let replay = std::cell::RefCell::new(original.clone());
        let mut changed = client.listen("org.a11y.atspi.Event.Object", "ChildrenChanged");
        update.nodes[0].semantic.children.reverse();
        update.nodes[0].children.reverse();
        attached.adapter.apply(&update);
        wait_for(
            &mut changed,
            "a reordered list with stable child identities",
            |message| {
                if signal_path(message) != list.1.as_str() {
                    return false;
                }
                let (kind, index, _, data, _): (
                    String,
                    i32,
                    i32,
                    OwnedValue,
                    HashMap<String, OwnedValue>,
                ) = message
                    .body()
                    .deserialize()
                    .expect("a children changed signal");
                let index = usize::try_from(index).expect("the child index is provided");
                let child: Object = data.try_into().expect("the moved child's object");
                let mut order = replay.borrow_mut();
                match kind.as_str() {
                    "remove" => assert_eq!(order.remove(index), child),
                    "add" => order.insert(index, child),
                    action => panic!("unexpected child action {action}"),
                }
                order.iter().eq(original.iter().rev())
            },
        );
        assert_eq!(client.children(&list), replay.into_inner());
    }

    fn child() {
        let client = Client::connect();
        let tests: &[Case] = &[
            (
                "the_tree_is_published_only_after_an_assistive_client_connects",
                the_tree_is_published_only_after_an_assistive_client_connects,
            ),
            (
                "a_button_is_exposed_with_its_name_and_push_button_role",
                a_button_is_exposed_with_its_name_and_push_button_role,
            ),
            (
                "invoking_the_default_action_presses_the_button",
                invoking_the_default_action_presses_the_button,
            ),
            (
                "editable_text_exposes_its_value_and_caret",
                editable_text_exposes_its_value_and_caret,
            ),
            (
                "window_focus_changes_raise_focus_events",
                window_focus_changes_raise_focus_events,
            ),
            (
                "a_returning_screen_reader_gets_the_full_tree_under_a_new_epoch",
                a_returning_screen_reader_gets_the_full_tree_under_a_new_epoch,
            ),
            (
                "a_title_change_reaches_the_screen_reader_while_the_tree_is_unchanged",
                a_title_change_reaches_the_screen_reader_while_the_tree_is_unchanged,
            ),
            (
                "the_app_root_keeps_its_own_role_inside_the_window_frame",
                the_app_root_keeps_its_own_role_inside_the_window_frame,
            ),
            (
                "the_window_frame_spans_the_app_and_finds_controls_under_a_point",
                the_window_frame_spans_the_app_and_finds_controls_under_a_point,
            ),
            (
                "a_multiline_editor_is_announced_as_multi_line_and_a_field_as_single_line",
                a_multiline_editor_is_announced_as_multi_line_and_a_field_as_single_line,
            ),
            (
                "a_disclosure_reports_collapsed_and_then_expanded",
                a_disclosure_reports_collapsed_and_then_expanded,
            ),
            (
                "a_heading_reports_its_declared_level",
                a_heading_reports_its_declared_level,
            ),
            (
                "actions_open_menus_toggle_disclosures_and_scroll_only_supported_axes",
                actions_open_menus_toggle_disclosures_and_scroll_only_supported_axes,
            ),
            (
                "navigating_virtual_table_cells_reports_logical_indexes_and_headers",
                navigating_virtual_table_cells_reports_logical_indexes_and_headers,
            ),
            (
                "an_assistive_client_can_replay_a_reordered_list_without_refetching_the_tree",
                an_assistive_client_can_replay_a_reordered_list_without_refetching_the_tree,
            ),
        ];
        for (name, test) in tests {
            test(&client);
            eprintln!("test {name} ... ok");
        }
        eprintln!("atspi: {} passed", tests.len());
    }
}
