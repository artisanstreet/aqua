use aqua_core::NodeId;

use crate::tree::UiTree;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowEdge {
    First,
    Last,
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
    }
}
