use std::collections::BTreeMap;

use accesskit::Role;
use accesskit_consumer::{FullNodeId, NodeRef, common_filter};

#[derive(Clone, Copy)]
pub struct Cell {
    pub id: FullNodeId,
    pub row: usize,
    pub column: usize,
    pub row_span: usize,
    pub column_span: usize,
    pub selected: bool,
}

pub struct Header {
    pub id: FullNodeId,
    pub label: String,
}

pub struct Row {
    pub id: FullNodeId,
    pub selected: bool,
}

pub struct Table {
    pub id: FullNodeId,
    pub row_count: usize,
    pub column_count: usize,
    pub rows: BTreeMap<usize, Row>,
    pub row_headers: BTreeMap<usize, Header>,
    pub column_headers: BTreeMap<usize, Header>,
    pub cells: Vec<Cell>,
}

fn is_table(role: Role) -> bool {
    matches!(
        role,
        Role::Table | Role::Grid | Role::TreeGrid | Role::ListGrid
    )
}

pub fn dimensions(node: NodeRef<'_>) -> Option<(usize, usize)> {
    if !is_table(node.role()) {
        return None;
    }
    Some((node.data().row_count()?, node.data().column_count()?))
}

pub fn container(mut node: NodeRef<'_>) -> Option<NodeRef<'_>> {
    while let Some(parent) = node.parent() {
        if is_table(parent.role()) {
            return Some(parent);
        }
        node = parent;
    }
    None
}

pub fn position(node: NodeRef<'_>) -> Option<(usize, usize)> {
    if !matches!(node.role(), Role::Cell | Role::GridCell) {
        return None;
    }
    let row = node.data().row_index()?;
    let column = node.data().column_index()?;
    let (rows, columns) = dimensions(container(node)?)?;
    (row < rows && column < columns).then_some((row, column))
}

impl Table {
    pub fn read(node: NodeRef<'_>) -> Option<Self> {
        let (row_count, column_count) = dimensions(node)?;
        let mut table = Self {
            id: node.id(),
            row_count,
            column_count,
            rows: BTreeMap::new(),
            row_headers: BTreeMap::new(),
            column_headers: BTreeMap::new(),
            cells: Vec::new(),
        };
        let mut pending: Vec<_> = node.filtered_children(common_filter).rev().collect();
        while let Some(item) = pending.pop() {
            if is_table(item.role()) {
                continue;
            }
            let id = item.id();
            let selected = item.is_selected() == Some(true);
            let data = item.data();
            let row = data.row_index().filter(|&i| i < row_count);
            let column = data.column_index().filter(|&i| i < column_count);
            let header = || Header {
                id,
                label: item
                    .label()
                    .or_else(|| item.value())
                    .unwrap_or_else(String::new),
            };
            match (item.role(), row, column) {
                (Role::Row, Some(index), _) => {
                    table.rows.insert(index, Row { id, selected });
                }
                (Role::ColumnHeader, _, Some(index)) => {
                    table.column_headers.insert(index, header());
                    continue;
                }
                (Role::RowHeader, Some(index), _) => {
                    table.row_headers.insert(index, header());
                    continue;
                }
                (Role::Cell | Role::GridCell, Some(row), Some(column)) => {
                    table.cells.push(Cell {
                        id,
                        row,
                        column,
                        row_span: data.row_span().unwrap_or(1).clamp(1, row_count - row),
                        column_span: data
                            .column_span()
                            .unwrap_or(1)
                            .clamp(1, column_count - column),
                        selected: selected || table.rows.get(&row).is_some_and(|row| row.selected),
                    });
                    continue;
                }
                _ => {}
            }
            pending.extend(item.filtered_children(common_filter).rev());
        }
        Some(table)
    }

    pub fn cell_at(&self, row: usize, column: usize) -> Option<Cell> {
        self.cells.iter().copied().find(|cell| {
            (cell.row..cell.row + cell.row_span).contains(&row)
                && (cell.column..cell.column + cell.column_span).contains(&column)
        })
    }

    pub fn cell(&self, id: FullNodeId) -> Option<Cell> {
        self.cells.iter().copied().find(|cell| cell.id == id)
    }
}
