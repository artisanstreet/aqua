struct CountingSink {
    applied: Rc<std::cell::Cell<usize>>,
}

impl AccessSink for CountingSink {
    fn needs_snapshot(&self) -> bool {
        true
    }

    fn apply(&mut self, _update: &AccessTreeUpdate) {
        self.applied.set(self.applied.get() + 1);
    }

    fn drain_actions(&mut self) -> Vec<A11yActionRequest> {
        Vec::new()
    }
}

struct Revisioned {
    revision: std::cell::Cell<u64>,
    nodes: std::cell::Cell<usize>,
}

impl Application for Revisioned {
    fn on_window_event(&mut self, _ctx: &mut AppCtx, _id: AquaWindowId, _event: &WindowEvent) {}

    fn on_input(&mut self, _ctx: &mut AppCtx, _id: AquaWindowId, _event: &CoreInputEvent) {}

    fn build_scene(&mut self, _window: &ObservedWindowState, _now: Instant) -> Option<Instant> {
        None
    }

    fn a11y_nodes_for(
        &self,
        _id: AquaWindowId,
    ) -> Option<(aqua_core::NodeId, aqua_core::NodeId, Vec<A11yNode>)> {
        self.nodes.set(self.nodes.get() + 1);
        let root = aqua_core::NodeId::from_raw(aqua_core::id::RawId {
            index: 0,
            generation: 0,
        });
        Some((root, root, Vec::new()))
    }

    fn a11y_revision_for(&self, _id: AquaWindowId) -> Option<AccessRevision> {
        Some(AccessRevision {
            values: self.revision.get(),
            geometry: 0,
        })
    }
}

#[test]
fn connected_accessibility_skips_snapshots_while_the_revision_is_unchanged() {
    let (mut aqua, _probe, id) = headless();
    let applied = Rc::new(std::cell::Cell::new(0));
    aqua.windows.get_mut(&id).unwrap().access = Some(Box::new(CountingSink {
        applied: Rc::clone(&applied),
    }));
    let app = Revisioned {
        revision: std::cell::Cell::new(1),
        nodes: std::cell::Cell::new(0),
    };
    aqua.sync_access(&app, id);
    aqua.sync_access(&app, id);
    aqua.sync_access(&app, id);
    assert_eq!((applied.get(), app.nodes.get()), (1, 1));
    app.revision.set(2);
    aqua.sync_access(&app, id);
    assert_eq!((applied.get(), app.nodes.get()), (2, 2));
    aqua.windows.get_mut(&id).unwrap().access_epoch = 7;
    aqua.sync_access(&app, id);
    assert_eq!((applied.get(), app.nodes.get()), (3, 3));
}

struct TitleSink {
    titles: Rc<std::cell::RefCell<Vec<String>>>,
}

impl AccessSink for TitleSink {
    fn needs_snapshot(&self) -> bool {
        true
    }

    fn apply(&mut self, _update: &AccessTreeUpdate) {}

    fn drain_actions(&mut self) -> Vec<A11yActionRequest> {
        Vec::new()
    }

    fn window_title(&mut self, title: &str) {
        self.titles.borrow_mut().push(title.to_owned());
    }
}

#[test]
fn a_title_change_reaches_the_accessibility_sink_without_a_new_tree() {
    let (mut aqua, _probe, id) = headless();
    let titles = Rc::new(std::cell::RefCell::new(Vec::new()));
    aqua.windows.get_mut(&id).unwrap().access = Some(Box::new(TitleSink {
        titles: Rc::clone(&titles),
    }));
    let mut app = Revisioned {
        revision: std::cell::Cell::new(1),
        nodes: std::cell::Cell::new(0),
    };
    aqua.window_requests
        .push_back(WindowRequest::SetTitle(id, "Draft edited".into()));
    aqua.dispatch_window_requests(&mut app);
    assert_eq!(titles.borrow().as_slice(), ["Draft edited"]);
    assert_eq!(app.nodes.get(), 0);
}

struct BridgeSink {
    bridge: Arc<aqua_a11y::A11yBridge>,
    published: Rc<std::cell::RefCell<Vec<aqua_a11y::accesskit::TreeUpdate>>>,
}

impl AccessSink for BridgeSink {
    fn needs_snapshot(&self) -> bool {
        self.bridge.connection() == aqua_a11y::Connection::Connected
    }

    fn connection_epoch(&self) -> u64 {
        self.bridge.epoch()
    }

    fn missed_change(&mut self) {
        self.bridge.missed_change();
    }

    fn apply(&mut self, update: &AccessTreeUpdate) {
        self.published.borrow_mut().extend(self.bridge.snapshot(update));
    }

    fn drain_actions(&mut self) -> Vec<A11yActionRequest> {
        self.bridge.drain_actions()
    }
}

struct Labelled {
    revision: std::cell::Cell<u64>,
    label: std::cell::RefCell<String>,
}

impl Application for Labelled {
    fn on_window_event(&mut self, _ctx: &mut AppCtx, _id: AquaWindowId, _event: &WindowEvent) {}

    fn on_input(&mut self, _ctx: &mut AppCtx, _id: AquaWindowId, _event: &CoreInputEvent) {}

    fn build_scene(&mut self, _window: &ObservedWindowState, _now: Instant) -> Option<Instant> {
        None
    }

    fn a11y_nodes_for(
        &self,
        _id: AquaWindowId,
    ) -> Option<(aqua_core::NodeId, aqua_core::NodeId, Vec<A11yNode>)> {
        let root = aqua_core::NodeId::from_raw(aqua_core::id::RawId {
            index: 0,
            generation: 0,
        });
        let mut semantic = aqua_core::SemanticNode::new(root, aqua_core::Role::Dialog);
        semantic.label = self.label.borrow().clone();
        let node = A11yNode {
            semantic,
            bounds: None,
            scroll: aqua_core::Point::ZERO,
            children: Vec::new(),
            text: None,
        };
        Some((root, root, vec![node]))
    }

    fn a11y_revision_for(&self, _id: AquaWindowId) -> Option<AccessRevision> {
        Some(AccessRevision {
            values: self.revision.get(),
            geometry: 0,
        })
    }
}

fn root_label(update: &aqua_a11y::accesskit::TreeUpdate) -> Option<String> {
    let root = update.tree.as_ref().map(|tree| tree.root)?;
    update
        .nodes
        .iter()
        .find(|(id, _)| *id == root)
        .and_then(|(_, node)| node.label().map(str::to_owned))
}

#[test]
fn a_returning_screen_reader_never_starts_from_a_tree_that_changed_while_it_was_away() {
    use aqua_a11y::accesskit::{ActivationHandler, DeactivationHandler};

    let (mut aqua, _probe, id) = headless();
    let bridge = aqua_a11y::A11yBridge::new(Arc::new(|| {}));
    let published = Rc::new(std::cell::RefCell::new(Vec::new()));
    aqua.windows.get_mut(&id).unwrap().access = Some(Box::new(BridgeSink {
        bridge: Arc::clone(&bridge),
        published: Rc::clone(&published),
    }));
    let mut app = Labelled {
        revision: std::cell::Cell::new(1),
        label: std::cell::RefCell::new("Rename file".to_owned()),
    };
    let mut activation = aqua_a11y::BridgeActivationHandler::new(Arc::clone(&bridge));
    let mut deactivation = aqua_a11y::BridgeDeactivationHandler::new(Arc::clone(&bridge));
    let sync = |aqua: &mut Aqua, app: &mut Labelled| {
        aqua.sync_access_client(app, id);
        aqua.sync_access(app, id);
    };

    assert!(activation.request_initial_tree().is_none());
    sync(&mut aqua, &mut app);
    assert_eq!(
        published.borrow().last().and_then(root_label).as_deref(),
        Some("Rename file")
    );

    deactivation.deactivate_accessibility();
    sync(&mut aqua, &mut app);
    let returned = activation.request_initial_tree().unwrap();
    assert_eq!(root_label(&returned).as_deref(), Some("Rename file"));
    sync(&mut aqua, &mut app);

    deactivation.deactivate_accessibility();
    *app.label.borrow_mut() = "Delete file".to_owned();
    app.revision.set(2);
    sync(&mut aqua, &mut app);
    assert!(activation.request_initial_tree().is_none());
    sync(&mut aqua, &mut app);
    assert_eq!(
        published.borrow().last().and_then(root_label).as_deref(),
        Some("Delete file")
    );
}
