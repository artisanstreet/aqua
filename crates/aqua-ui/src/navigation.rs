use aqua_core::{EditingConventions, Key, KeyEvent, Modifiers, NamedKey, NodeId, Role};

use crate::tree::UiTree;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowEdge {
    First,
    Last,
    Column(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowFocus {
    pub container: NodeId,
    pub index: usize,
    pub edge: RowEdge,
    pub fallback: Option<NodeId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CollectionPart {
    Container { total: usize },
    Row { index: usize, total: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CollectionRow {
    pub(crate) container: NodeId,
    pub(crate) row: NodeId,
    pub(crate) index: usize,
    pub(crate) total: usize,
}

fn collection_part(tree: &UiTree, node: NodeId) -> Option<CollectionPart> {
    let collection = tree.get(node)?.semantics.collection.as_deref()?;
    match (
        collection.position_in_set,
        collection.row_index,
        collection.column_index,
        collection.set_size.or(collection.row_count),
    ) {
        (Some(position), None, None, Some(total)) if position > 0 => Some(CollectionPart::Row {
            index: position - 1,
            total,
        }),
        (None, Some(index), None, Some(total)) => Some(CollectionPart::Row { index, total }),
        (None, None, None, Some(total)) => Some(CollectionPart::Container { total }),
        _ => None,
    }
}

fn ancestors(tree: &UiTree, node: NodeId) -> impl Iterator<Item = NodeId> + '_ {
    std::iter::successors(Some(node), |node| tree.get(*node)?.parent)
}

pub(crate) fn enclosing_row(tree: &UiTree, node: NodeId) -> Option<CollectionRow> {
    let mut path = ancestors(tree, node);
    let (row, index, total) = path
        .by_ref()
        .find_map(|id| match collection_part(tree, id)? {
            CollectionPart::Row { index, total } => Some((id, index, total)),
            CollectionPart::Container { .. } => None,
        })?;
    let container = path.find(|id| {
        matches!(
            collection_part(tree, *id),
            Some(CollectionPart::Container { total: size }) if size == total
        )
    })?;
    Some(CollectionRow {
        container,
        row,
        index,
        total,
    })
}

#[must_use]
pub fn mounted_row(tree: &UiTree, container: NodeId, index: usize) -> Option<NodeId> {
    let mut pending = tree.get(container)?.children.clone();
    while let Some(node) = pending.pop() {
        match collection_part(tree, node) {
            Some(CollectionPart::Row { index: at, .. }) if at == index => return Some(node),
            Some(CollectionPart::Row { .. }) => {}
            _ => pending.extend(tree.get(node).map_or(&[][..], |record| &record.children)),
        }
    }
    None
}

fn step(row: CollectionRow, reverse: bool) -> Option<usize> {
    match reverse {
        false => Some(row.index + 1).filter(|index| *index < row.total),
        true => row.index.checked_sub(1),
    }
}

const fn edge_of(reverse: bool) -> RowEdge {
    match reverse {
        false => RowEdge::First,
        true => RowEdge::Last,
    }
}

#[must_use]
pub fn unmounted_row_between(
    tree: &UiTree,
    from: Option<NodeId>,
    to: Option<NodeId>,
    reverse: bool,
) -> Option<RowFocus> {
    let leaving = from
        .and_then(|from| enclosing_row(tree, from))
        .filter(|row| to.is_none_or(|to| !tree.is_within(to, row.row)));
    let target = match leaving {
        Some(row) => step(row, reverse).map(|index| (row.container, index)),
        None => {
            let entered = to.and_then(|to| enclosing_row(tree, to))?;
            let outside = from.is_none_or(|from| !tree.is_within(from, entered.container));
            let index = match reverse {
                false => 0,
                true => entered.total.checked_sub(1)?,
            };
            (outside && index != entered.index).then_some((entered.container, index))
        }
    };
    let (container, index) = target?;
    if roving_composite(tree, container).is_some()
        || tree
            .get(container)
            .and_then(|record| Kind::of(record.semantics.role))
            .is_some_and(Kind::roves)
    {
        return None;
    }
    mounted_row(tree, container, index)
        .is_none()
        .then_some(RowFocus {
            container,
            index,
            edge: edge_of(reverse),
            fallback: to,
        })
}

#[must_use]
pub fn row_focus_target(tree: &UiTree, row: NodeId, edge: RowEdge) -> Option<NodeId> {
    let mut inside = crate::events::focusable_nodes(tree)
        .into_iter()
        .filter(|node| tree.is_within(*node, row));
    match edge {
        RowEdge::First => inside.next(),
        RowEdge::Last => inside.last(),
        RowEdge::Column(column) => {
            let inside: Vec<_> = inside.collect();
            inside
                .iter()
                .copied()
                .find(|node| column_of(tree, *node) == Some(column))
                .or_else(|| inside.first().copied())
        }
    }
}

const TYPE_AHEAD_SECS: f64 = 0.7;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum TypeAhead {
    #[default]
    Idle,
    Typing {
        composite: NodeId,
        prefix: String,
        typed_at: f64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    List,
    ListBox,
    Menu,
    Tree,
    Grid,
}

impl Kind {
    const fn of(role: Role) -> Option<Self> {
        match role {
            Role::List => Some(Self::List),
            Role::ListBox => Some(Self::ListBox),
            Role::Menu => Some(Self::Menu),
            Role::Tree => Some(Self::Tree),
            Role::Table => Some(Self::Grid),
            _ => None,
        }
    }

    const fn types_ahead(self, role: Role) -> bool {
        match self {
            Self::ListBox | Self::Menu | Self::Tree => true,
            Self::List | Self::Grid => matches!(
                role,
                Role::List
                    | Role::ListItem
                    | Role::Table
                    | Role::Row
                    | Role::Cell
                    | Role::Group
                    | Role::Text
            ),
        }
    }

    const fn roves(self) -> bool {
        matches!(self, Self::ListBox | Self::Menu | Self::Tree)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Flow {
    Vertical,
    Horizontal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Composite {
    Linear { flow: Flow, wraps: bool },
    Tree,
    Grid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Previous,
    Next,
    First,
    Last,
    Parent,
    Child,
    Left,
    Right,
    RowStart,
    RowEnd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    Move(Step),
    OpenSubmenu,
    CloseSubmenu,
    Type(char),
}

fn command(
    kind: Kind,
    focused: Role,
    composite: Composite,
    key: &KeyEvent,
    conventions: EditingConventions,
) -> Option<Command> {
    let shortcut =
        key.modifiers.contains(Modifiers::CONTROL) || key.modifiers.contains(Modifiers::LOGO);
    let platform_jump = match conventions {
        EditingConventions::Mac => key.modifiers.contains(Modifiers::LOGO),
        EditingConventions::Pc => key.modifiers.contains(Modifiers::CONTROL),
    };
    let mac_jump = conventions == EditingConventions::Mac && platform_jump;
    let plain = key.modifiers.is_empty();
    let vertical = matches!(
        composite,
        Composite::Linear {
            flow: Flow::Vertical,
            ..
        } | Composite::Tree
    );
    let horizontal = matches!(
        composite,
        Composite::Linear {
            flow: Flow::Horizontal,
            ..
        }
    );
    let menu = kind == Kind::Menu;
    let named = match key.key {
        Key::Named(named) => Some(named),
        Key::Char(_) => None,
    };
    match (composite, named) {
        (_, Some(NamedKey::Up)) if mac_jump && vertical => Some(Command::Move(Step::First)),
        (_, Some(NamedKey::Down)) if mac_jump && vertical => Some(Command::Move(Step::Last)),
        (Composite::Grid, Some(NamedKey::Home)) if platform_jump => {
            Some(Command::Move(Step::First))
        }
        (Composite::Grid, Some(NamedKey::End)) if platform_jump => Some(Command::Move(Step::Last)),
        _ if !plain => match key.key {
            Key::Char(character)
                if kind.types_ahead(focused)
                    && !shortcut
                    && !key.modifiers.contains(Modifiers::ALT)
                    && !character.is_control() =>
            {
                Some(Command::Type(character))
            }
            _ => None,
        },
        (Composite::Grid, Some(NamedKey::Home)) => Some(Command::Move(Step::RowStart)),
        (Composite::Grid, Some(NamedKey::End)) => Some(Command::Move(Step::RowEnd)),
        (Composite::Grid, Some(NamedKey::Left)) => Some(Command::Move(Step::Left)),
        (Composite::Grid, Some(NamedKey::Right)) => Some(Command::Move(Step::Right)),
        (Composite::Tree, Some(NamedKey::Left)) => Some(Command::Move(Step::Parent)),
        (Composite::Tree, Some(NamedKey::Right)) => Some(Command::Move(Step::Child)),
        (_, Some(NamedKey::Up)) if !horizontal => Some(Command::Move(Step::Previous)),
        (_, Some(NamedKey::Down)) if !horizontal => Some(Command::Move(Step::Next)),
        (_, Some(NamedKey::Left)) if horizontal => Some(Command::Move(Step::Previous)),
        (_, Some(NamedKey::Right)) if horizontal => Some(Command::Move(Step::Next)),
        (_, Some(NamedKey::Down)) if menu => Some(Command::OpenSubmenu),
        (_, Some(NamedKey::Right)) if menu => Some(Command::OpenSubmenu),
        (_, Some(NamedKey::Left)) if menu => Some(Command::CloseSubmenu),
        (_, Some(NamedKey::Home)) => Some(Command::Move(Step::First)),
        (_, Some(NamedKey::End)) => Some(Command::Move(Step::Last)),
        (_, None) => match key.key {
            Key::Char(character) if kind.types_ahead(focused) && !character.is_control() => {
                Some(Command::Type(character))
            }
            _ => None,
        },
        _ => None,
    }
}

fn nearest_composite(tree: &UiTree, node: NodeId) -> Option<(NodeId, Kind)> {
    ancestors(tree, node)
        .find_map(|id| Kind::of(tree.get(id)?.semantics.role).map(|kind| (id, kind)))
}

#[must_use]
pub fn roving_composite(tree: &UiTree, node: NodeId) -> Option<NodeId> {
    ancestors(tree, node)
        .skip(1)
        .find(|id| {
            tree.get(*id)
                .and_then(|record| Kind::of(record.semantics.role))
                .is_some()
        })
        .filter(|id| {
            tree.get(*id)
                .and_then(|record| Kind::of(record.semantics.role))
                .is_some_and(Kind::roves)
        })
}

fn active_stop(tree: &UiTree, composite: NodeId, members: &[NodeId]) -> Option<NodeId> {
    let current = |node: &NodeId| members.contains(node);
    tree.focused()
        .filter(current)
        .or_else(|| tree.roving.get(&composite).copied().filter(current))
        .or_else(|| {
            members.iter().copied().find(|node| {
                tree.get(*node)
                    .is_some_and(|record| record.semantics.selected)
            })
        })
        .or_else(|| members.first().copied())
}

#[must_use]
pub fn tab_stops(tree: &UiTree, order: Vec<NodeId>) -> Vec<NodeId> {
    let mut members: std::collections::HashMap<NodeId, Vec<NodeId>> =
        std::collections::HashMap::new();
    let owners: Vec<Option<NodeId>> = order
        .iter()
        .map(|node| {
            let owner = roving_composite(tree, *node);
            if let Some(owner) = owner {
                members.entry(owner).or_default().push(*node);
            }
            owner
        })
        .collect();
    let stops: std::collections::HashMap<NodeId, Option<NodeId>> = members
        .iter()
        .map(|(owner, members)| (*owner, active_stop(tree, *owner, members)))
        .collect();
    order
        .into_iter()
        .zip(owners)
        .filter(|(node, owner)| owner.is_none_or(|owner| stops.get(&owner) == Some(&Some(*node))))
        .map(|(node, _)| node)
        .collect()
}

#[must_use]
pub fn in_menu(tree: &UiTree, node: NodeId) -> bool {
    nearest_composite(tree, node).is_some_and(|(_, kind)| kind == Kind::Menu)
}

fn items(tree: &UiTree, composite: NodeId) -> Vec<NodeId> {
    let mut found = Vec::new();
    let mut pending: Vec<NodeId> = tree
        .get(composite)
        .map_or(&[][..], |record| &record.children)
        .iter()
        .rev()
        .copied()
        .collect();
    while let Some(node) = pending.pop() {
        let Some(record) = tree.get(node) else {
            continue;
        };
        if Kind::of(record.semantics.role).is_some() || tree.is_portal(node) {
            continue;
        }
        if record.focusable
            && !tree.is_disabled(node)
            && !tree.is_access_hidden(node)
            && tree.in_modal_domain(node)
        {
            found.push(node);
        }
        pending.extend(record.children.iter().rev().copied());
    }
    found
}

fn flow(tree: &UiTree, items: &[NodeId]) -> Flow {
    let bounds: Vec<_> = items.iter().filter_map(|item| tree.rect(*item)).collect();
    let Some(first) = bounds.first() else {
        return Flow::Vertical;
    };
    let one_row = bounds.len() > 1
        && bounds
            .windows(2)
            .all(|pair| pair[1].x >= pair[0].right() - 0.5)
        && bounds
            .iter()
            .all(|rect| rect.y < first.bottom() && rect.bottom() > first.y);
    match one_row {
        true => Flow::Horizontal,
        false => Flow::Vertical,
    }
}

fn column_of(tree: &UiTree, node: NodeId) -> Option<usize> {
    ancestors(tree, node).find_map(|id| tree.get(id)?.semantics.collection.as_deref()?.column_index)
}

fn tree_item(tree: &UiTree, node: NodeId) -> Option<NodeId> {
    ancestors(tree, node).find(|id| {
        tree.get(*id)
            .is_some_and(|record| record.semantics.role == Role::TreeItem)
    })
}

fn tree_parent(tree: &UiTree, node: NodeId) -> Option<NodeId> {
    let item = tree_item(tree, node)?;
    tree_item(tree, tree.get(item)?.parent?)
}

fn label(tree: &UiTree, node: NodeId) -> String {
    let record = tree.get(node);
    match record.map(|record| record.semantics.label.as_str()) {
        Some(label) if !label.is_empty() => label.to_lowercase(),
        _ => {
            let mut pending = vec![node];
            let mut words = Vec::new();
            while let Some(id) = pending.pop() {
                let Some(record) = tree.get(id) else {
                    continue;
                };
                match &record.kind {
                    crate::tree::NodeKind::Text(text) if !text.password && !text.is_editable() => {
                        words.push(text.text().to_owned())
                    }
                    _ => pending.extend(record.children.iter().rev().copied()),
                }
            }
            words.join(" ").trim().to_lowercase()
        }
    }
}

enum Target {
    Node(NodeId),
    Row(RowFocus),
    Stay,
}

fn beyond(tree: &UiTree, edge_item: NodeId, forward: bool) -> Option<RowFocus> {
    let row = enclosing_row(tree, edge_item)?;
    let index = step(row, !forward)?;
    mounted_row(tree, row.container, index)
        .is_none()
        .then_some(RowFocus {
            container: row.container,
            index,
            edge: match column_of(tree, edge_item) {
                Some(column) => RowEdge::Column(column),
                None => edge_of(!forward),
            },
            fallback: None,
        })
}

fn collection_end(tree: &UiTree, item: NodeId, last: bool) -> Option<RowFocus> {
    let row = enclosing_row(tree, item)?;
    let index = match last {
        false => 0,
        true => row.total.checked_sub(1)?,
    };
    mounted_row(tree, row.container, index)
        .is_none()
        .then_some(RowFocus {
            container: row.container,
            index,
            edge: edge_of(last),
            fallback: None,
        })
}

fn grid_rows(tree: &UiTree, items: &[NodeId]) -> Vec<Vec<NodeId>> {
    let mut rows: Vec<(Option<NodeId>, Vec<NodeId>)> = Vec::new();
    for item in items {
        let row = enclosing_row(tree, *item).map(|row| row.row);
        match rows.last_mut() {
            Some((current, members)) if *current == row => members.push(*item),
            _ => rows.push((row, vec![*item])),
        }
    }
    rows.into_iter().map(|(_, members)| members).collect()
}

fn grid_target(tree: &UiTree, items: &[NodeId], from: Option<NodeId>, step: Step) -> Target {
    let rows = grid_rows(tree, items);
    let position = from.and_then(|from| {
        rows.iter().enumerate().find_map(|(row, members)| {
            members
                .iter()
                .position(|member| *member == from)
                .map(|column| (row, column))
        })
    });
    let Some((row, column)) = position else {
        return items
            .first()
            .map_or(Target::Stay, |first| Target::Node(*first));
    };
    let current = rows[row][column];
    let same_column = |members: &[NodeId]| {
        let wanted = column_of(tree, current);
        members
            .iter()
            .copied()
            .find(|member| wanted.is_some() && column_of(tree, *member) == wanted)
            .or_else(|| {
                members
                    .get(column.min(members.len().saturating_sub(1)))
                    .copied()
            })
    };
    let vertical = |forward: bool| {
        let next = match forward {
            true => rows.get(row + 1),
            false => row.checked_sub(1).and_then(|row| rows.get(row)),
        };
        match next.and_then(|members| same_column(members)) {
            Some(node) => Target::Node(node),
            None => beyond(tree, current, forward).map_or(Target::Stay, Target::Row),
        }
    };
    let pick = |node: Option<&NodeId>| node.map_or(Target::Stay, |node| Target::Node(*node));
    match step {
        Step::Previous => vertical(false),
        Step::Next => vertical(true),
        Step::Left => pick(
            column
                .checked_sub(1)
                .and_then(|column| rows[row].get(column)),
        ),
        Step::Right => pick(rows[row].get(column + 1)),
        Step::RowStart => pick(rows[row].first()),
        Step::RowEnd => pick(rows[row].last()),
        Step::First => {
            collection_end(tree, current, false).map_or_else(|| pick(items.first()), Target::Row)
        }
        Step::Last => {
            collection_end(tree, current, true).map_or_else(|| pick(items.last()), Target::Row)
        }
        Step::Parent | Step::Child => Target::Stay,
    }
}

fn linear_target(
    tree: &UiTree,
    composite: Composite,
    items: &[NodeId],
    from: Option<NodeId>,
    step: Step,
) -> Target {
    let wraps = matches!(composite, Composite::Linear { wraps: true, .. });
    let position = from.and_then(|from| items.iter().position(|item| *item == from));
    let pick = |index: Option<usize>| {
        index
            .and_then(|index| items.get(index))
            .map_or(Target::Stay, |node| Target::Node(*node))
    };
    let Some(position) = position else {
        return match step {
            Step::Previous | Step::Last => pick(items.len().checked_sub(1)),
            _ => pick(Some(0)),
        };
    };
    let current = items[position];
    match step {
        Step::Previous => match position.checked_sub(1) {
            Some(index) => pick(Some(index)),
            None => match beyond(tree, current, false) {
                Some(row) => Target::Row(row),
                None if wraps => pick(items.len().checked_sub(1)),
                None => Target::Stay,
            },
        },
        Step::Next => match items.get(position + 1) {
            Some(node) => Target::Node(*node),
            None => match beyond(tree, current, true) {
                Some(row) => Target::Row(row),
                None if wraps => pick(Some(0)),
                None => Target::Stay,
            },
        },
        Step::First => {
            collection_end(tree, current, false).map_or_else(|| pick(Some(0)), Target::Row)
        }
        Step::Last => collection_end(tree, current, true)
            .map_or_else(|| pick(items.len().checked_sub(1)), Target::Row),
        Step::Parent => tree_parent(tree, current)
            .and_then(|parent| {
                items
                    .iter()
                    .copied()
                    .find(|item| tree_item(tree, *item) == Some(parent))
            })
            .map_or(Target::Stay, Target::Node),
        Step::Child => {
            let own = tree_item(tree, current);
            items[position + 1..]
                .iter()
                .copied()
                .find(|item| {
                    own.is_some()
                        && tree_item(tree, *item).and_then(|item| tree_parent(tree, item)) == own
                })
                .map_or(Target::Stay, Target::Node)
        }
        Step::Left | Step::Right | Step::RowStart | Step::RowEnd => Target::Stay,
    }
}

fn type_ahead(
    tree: &mut UiTree,
    composite: NodeId,
    items: &[NodeId],
    from: Option<NodeId>,
    character: char,
) -> Option<Target> {
    let now = tree.control_clock();
    let typed: String = character.to_lowercase().collect();
    let prefix = match std::mem::take(&mut tree.type_ahead) {
        TypeAhead::Typing {
            composite: owner,
            prefix,
            typed_at,
        } if owner == composite && now - typed_at <= TYPE_AHEAD_SECS => Some(prefix),
        _ => None,
    };
    if prefix.is_none() && character == ' ' {
        return None;
    }
    let prefix = match prefix {
        Some(prefix) if prefix != typed => prefix + &typed,
        _ => typed,
    };
    let start = from.and_then(|from| items.iter().position(|item| *item == from));
    let len = items.len();
    let skip_current = prefix.chars().count() == 1;
    let found = (0..len)
        .map(|offset| match start {
            Some(start) => (start + offset + usize::from(skip_current)) % len,
            None => offset,
        })
        .map(|index| items[index])
        .find(|item| label(tree, *item).starts_with(&prefix))?;
    tree.type_ahead = TypeAhead::Typing {
        composite,
        prefix,
        typed_at: now,
    };
    Some(Target::Node(found))
}

fn composite(tree: &UiTree, kind: Kind, members: &[NodeId]) -> Composite {
    match kind {
        Kind::List | Kind::ListBox | Kind::Menu => Composite::Linear {
            flow: flow(tree, members),
            wraps: kind == Kind::Menu,
        },
        Kind::Tree => Composite::Tree,
        Kind::Grid => Composite::Grid,
    }
}

fn open_submenu(tree: &mut UiTree, item: NodeId) -> bool {
    let opens = tree.get(item).is_some_and(|record| record.opens_menu)
        && tree.has_action(item, crate::tree::ActionKind::Activate);
    if opens {
        tree.fire_action(crate::tree::ActionEvent {
            source: None,
            node: item,
            kind: crate::tree::ActionKind::Activate,
            text: None,
            focused: None,
            request: None,
        });
    }
    opens
}

fn close_submenu(tree: &mut UiTree, menu: NodeId, item: NodeId) -> bool {
    let in_popup = ancestors(tree, menu).any(|node| tree.is_portal(node));
    if in_popup {
        tree.control_router
            .request(crate::controls::ControlRequest::CloseSubmenu { item });
    }
    in_popup
}

pub(crate) fn navigate(tree: &mut UiTree, key: &KeyEvent) -> bool {
    let Some(focused) = tree.focused() else {
        return false;
    };
    let Some((owner, kind)) = nearest_composite(tree, focused) else {
        return false;
    };
    let members = items(tree, owner);
    let composite = composite(tree, kind, &members);
    let role = tree
        .get(focused)
        .expect("invariant: focused node exists")
        .semantics
        .role;
    let Some(command) = command(kind, role, composite, key, tree.editing_conventions()) else {
        return false;
    };
    let from = Some(focused).filter(|focused| *focused != owner);
    let target = match command {
        Command::Move(step) => {
            tree.type_ahead = TypeAhead::Idle;
            match composite {
                Composite::Grid => grid_target(tree, &members, from, step),
                Composite::Linear { .. } | Composite::Tree => {
                    linear_target(tree, composite, &members, from, step)
                }
            }
        }
        Command::OpenSubmenu => return from.is_some_and(|item| open_submenu(tree, item)),
        Command::CloseSubmenu => return from.is_some_and(|item| close_submenu(tree, owner, item)),
        Command::Type(character) => match type_ahead(tree, owner, &members, from, character) {
            Some(target) => target,
            None => return false,
        },
    };
    match target {
        Target::Node(node) => {
            if tree.set_focused(Some(node)) {
                tree.scroll_into_view(node);
            }
        }
        Target::Row(row) => tree
            .control_router
            .request(crate::controls::ControlRequest::FocusCollectionRow(row)),
        Target::Stay => {}
    }
    true
}
