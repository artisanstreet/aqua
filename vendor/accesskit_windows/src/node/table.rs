use super::*;
use accesskit_navigation::{Table, container, dimensions, position};

pub(super) enum Axis {
    Row,
    Column,
}

fn int(value: usize) -> i32 {
    value.min(i32::MAX as usize) as i32
}

impl NodeWrapper<'_> {
    pub(super) fn is_grid(&self) -> bool {
        dimensions(*self.node).is_some()
    }

    pub(super) fn is_grid_item(&self) -> bool {
        position(*self.node).is_some()
    }

    pub(super) fn row_count(&self) -> i32 {
        self.node.data().row_count().map_or(0, int)
    }

    pub(super) fn column_count(&self) -> i32 {
        self.node.data().column_count().map_or(0, int)
    }

    pub(super) fn row_index(&self) -> i32 {
        self.node.data().row_index().map_or(-1, int)
    }

    pub(super) fn column_index(&self) -> i32 {
        self.node.data().column_index().map_or(-1, int)
    }

    fn span(&self, axis: Axis) -> i32 {
        let Some((rows, columns)) = container(*self.node).and_then(dimensions) else {
            return 0;
        };
        let data = self.node.data();
        let (count, index, span) = match axis {
            Axis::Row => (rows, data.row_index(), data.row_span()),
            Axis::Column => (columns, data.column_index(), data.column_span()),
        };
        let available = count.saturating_sub(index.unwrap_or(count));
        int(span.unwrap_or(1).max(1).min(available))
    }

    pub(super) fn row_span(&self) -> i32 {
        self.span(Axis::Row)
    }

    pub(super) fn column_span(&self) -> i32 {
        self.span(Axis::Column)
    }
}

impl PlatformNode {
    pub(super) fn grid_item(&self, row: i32, column: i32) -> Result<IRawElementProviderSimple> {
        self.resolve_with_context(|node, context| {
            let table = Table::read(node).ok_or_else(element_not_available)?;
            if row < 0
                || column < 0
                || row as usize >= table.row_count
                || column as usize >= table.column_count
            {
                return Err(invalid_arg());
            }
            let cell = table
                .cell_at(row as usize, column as usize)
                .ok_or_else(element_not_available)?;
            Ok(context
                .get_or_create_platform_node(cell.id)
                .into_interface())
        })
    }

    pub(super) fn containing_grid(&self) -> Result<IRawElementProviderSimple> {
        self.resolve_with_context(|node, context| {
            let table = container(node).ok_or_else(element_not_available)?;
            Ok(context
                .get_or_create_platform_node(table.id())
                .into_interface())
        })
    }

    pub(super) fn table_headers(&self, axis: Axis) -> Result<*mut SAFEARRAY> {
        self.resolve_with_context(|node, context| {
            let (table, range) = match Table::read(node) {
                Some(table) => (table, 0..usize::MAX),
                None => {
                    let table = container(node)
                        .and_then(Table::read)
                        .ok_or_else(element_not_available)?;
                    let cell = table.cell(node.id()).ok_or_else(element_not_available)?;
                    let range = match axis {
                        Axis::Row => cell.row..cell.row + cell.row_span,
                        Axis::Column => cell.column..cell.column + cell.column_span,
                    };
                    (table, range)
                }
            };
            let headers = match axis {
                Axis::Row => table.row_headers,
                Axis::Column => table.column_headers,
            };
            let providers = headers
                .range(range)
                .map(|(_, header)| {
                    let provider: IRawElementProviderSimple = context
                        .get_or_create_platform_node(header.id)
                        .into_interface();
                    provider.cast::<IUnknown>()
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(safe_array_from_com_slice(&providers))
        })
    }
}
