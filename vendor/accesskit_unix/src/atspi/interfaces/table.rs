use std::collections::BTreeMap;

use accesskit_atspi_common::{Cell, FullNodeId, PlatformNode, Table};
use zbus::{fdo, interface, names::OwnedUniqueName};

use crate::atspi::{ObjectId, OwnedObjectAddress};

pub(crate) struct TableInterface {
    bus_name: OwnedUniqueName,
    node: PlatformNode,
}

pub(crate) struct TableCellInterface(TableInterface);

fn number(index: usize) -> fdo::Result<i32> {
    i32::try_from(index).map_err(|error| fdo::Error::LimitsExceeded(error.to_string()))
}

fn coordinate(table: &Table, index: i32) -> Option<(usize, usize)> {
    if index < 0 || table.column_count == 0 {
        return None;
    }
    let index = index as usize;
    let row = index / table.column_count;
    (row < table.row_count).then_some((row, index % table.column_count))
}

fn axis_selection(table: &Table, rows: bool) -> fdo::Result<Vec<i32>> {
    let mut selected = BTreeMap::<usize, usize>::new();
    for cell in table.cells.iter().filter(|cell| cell.selected) {
        let (index, size) = match rows {
            true => (cell.row, cell.column_span),
            false => (cell.column, cell.row_span),
        };
        *selected.entry(index).or_default() += size;
    }
    if rows {
        for (&index, row) in &table.rows {
            if row.selected {
                selected.insert(index, table.column_count);
            }
        }
    }
    let expected = if rows {
        table.column_count
    } else {
        table.row_count
    };
    selected
        .into_iter()
        .filter_map(|(i, n)| (n == expected).then(|| number(i)))
        .collect()
}

impl TableInterface {
    pub fn new(bus_name: OwnedUniqueName, node: PlatformNode) -> Self {
        Self { bus_name, node }
    }

    fn snapshot(&self) -> fdo::Result<Table> {
        self.node
            .table()
            .map_err(|error| crate::util::map_error_from_node(&self.node, error))
    }

    fn address(&self, node: FullNodeId) -> OwnedObjectAddress {
        ObjectId::Node {
            adapter: self.node.adapter_id(),
            node,
        }
        .to_address(&self.bus_name)
    }

    fn optional_address(&self, node: Option<FullNodeId>) -> (OwnedObjectAddress,) {
        (node.map_or_else(OwnedObjectAddress::null, |id| self.address(id)),)
    }

    fn cell(&self, row: i32, column: i32) -> fdo::Result<Option<Cell>> {
        if row < 0 || column < 0 {
            return Ok(None);
        }
        Ok(self.snapshot()?.cell_at(row as usize, column as usize))
    }
}

#[interface(name = "org.a11y.atspi.Table")]
impl TableInterface {
    #[zbus(property)]
    fn n_rows(&self) -> fdo::Result<i32> {
        number(self.snapshot()?.row_count)
    }

    #[zbus(property)]
    fn n_columns(&self) -> fdo::Result<i32> {
        number(self.snapshot()?.column_count)
    }

    #[zbus(property)]
    fn caption(&self) -> OwnedObjectAddress {
        OwnedObjectAddress::null()
    }

    #[zbus(property)]
    fn summary(&self) -> OwnedObjectAddress {
        OwnedObjectAddress::null()
    }

    #[zbus(property)]
    fn n_selected_rows(&self) -> fdo::Result<i32> {
        number(self.get_selected_rows()?.len())
    }

    #[zbus(property)]
    fn n_selected_columns(&self) -> fdo::Result<i32> {
        number(self.get_selected_columns()?.len())
    }

    fn get_accessible_at(&self, row: i32, column: i32) -> fdo::Result<(OwnedObjectAddress,)> {
        Ok(self.optional_address(self.cell(row, column)?.map(|cell| cell.id)))
    }

    fn get_index_at(&self, row: i32, column: i32) -> fdo::Result<i32> {
        let table = self.snapshot()?;
        if row < 0
            || column < 0
            || row as usize >= table.row_count
            || column as usize >= table.column_count
        {
            return Ok(-1);
        }
        let index = (row as usize)
            .checked_mul(table.column_count)
            .and_then(|index| index.checked_add(column as usize))
            .ok_or_else(|| fdo::Error::LimitsExceeded("table index overflows".into()))?;
        number(index)
    }

    fn get_row_at_index(&self, index: i32) -> fdo::Result<i32> {
        coordinate(&self.snapshot()?, index).map_or(Ok(-1), |(row, _)| number(row))
    }

    fn get_column_at_index(&self, index: i32) -> fdo::Result<i32> {
        coordinate(&self.snapshot()?, index).map_or(Ok(-1), |(_, column)| number(column))
    }

    fn get_row_header(&self, row: i32) -> fdo::Result<(OwnedObjectAddress,)> {
        Ok(self.optional_address(
            self.snapshot()?
                .row_headers
                .get(&(row as usize))
                .map(|header| header.id),
        ))
    }

    fn get_column_header(&self, column: i32) -> fdo::Result<(OwnedObjectAddress,)> {
        Ok(self.optional_address(
            self.snapshot()?
                .column_headers
                .get(&(column as usize))
                .map(|header| header.id),
        ))
    }

    fn get_row_description(&self, row: i32) -> fdo::Result<String> {
        Ok(self
            .snapshot()?
            .row_headers
            .get(&(row as usize))
            .map_or_else(String::new, |header| header.label.clone()))
    }

    fn get_column_description(&self, column: i32) -> fdo::Result<String> {
        Ok(self
            .snapshot()?
            .column_headers
            .get(&(column as usize))
            .map_or_else(String::new, |header| header.label.clone()))
    }

    fn get_row_extent_at(&self, row: i32, column: i32) -> fdo::Result<i32> {
        self.cell(row, column)?
            .map_or(Ok(0), |cell| number(cell.row_span))
    }

    fn get_column_extent_at(&self, row: i32, column: i32) -> fdo::Result<i32> {
        self.cell(row, column)?
            .map_or(Ok(0), |cell| number(cell.column_span))
    }

    fn get_row_column_extents_at_index(
        &self,
        index: i32,
    ) -> fdo::Result<(bool, i32, i32, i32, i32, bool)> {
        let table = self.snapshot()?;
        match coordinate(&table, index).and_then(|(row, column)| table.cell_at(row, column)) {
            Some(cell) => Ok((
                true,
                number(cell.row)?,
                number(cell.column)?,
                number(cell.row_span)?,
                number(cell.column_span)?,
                cell.selected,
            )),
            None => Ok((false, -1, -1, 0, 0, false)),
        }
    }

    fn get_selected_rows(&self) -> fdo::Result<Vec<i32>> {
        axis_selection(&self.snapshot()?, true)
    }

    fn get_selected_columns(&self) -> fdo::Result<Vec<i32>> {
        axis_selection(&self.snapshot()?, false)
    }

    fn is_row_selected(&self, row: i32) -> fdo::Result<bool> {
        Ok(self.get_selected_rows()?.contains(&row))
    }

    fn is_column_selected(&self, column: i32) -> fdo::Result<bool> {
        Ok(self.get_selected_columns()?.contains(&column))
    }

    fn is_selected(&self, row: i32, column: i32) -> fdo::Result<bool> {
        Ok(self.cell(row, column)?.is_some_and(|cell| cell.selected))
    }

    fn add_row_selection(&self, _row: i32) -> bool {
        false
    }
    fn remove_row_selection(&self, _row: i32) -> bool {
        false
    }
    fn add_column_selection(&self, _column: i32) -> bool {
        false
    }
    fn remove_column_selection(&self, _column: i32) -> bool {
        false
    }
}

impl TableCellInterface {
    pub fn new(bus_name: OwnedUniqueName, node: PlatformNode) -> Self {
        Self(TableInterface::new(bus_name, node))
    }

    fn resolve(&self) -> fdo::Result<(Table, Cell)> {
        self.0
            .node
            .containing_table()
            .map_err(|error| crate::util::map_error_from_node(&self.0.node, error))
    }
}

#[interface(name = "org.a11y.atspi.TableCell")]
impl TableCellInterface {
    #[zbus(property)]
    fn position(&self) -> fdo::Result<(i32, i32)> {
        let (_, cell) = self.resolve()?;
        Ok((number(cell.row)?, number(cell.column)?))
    }

    #[zbus(property)]
    fn row_span(&self) -> fdo::Result<i32> {
        number(self.resolve()?.1.row_span)
    }

    #[zbus(property)]
    fn column_span(&self) -> fdo::Result<i32> {
        number(self.resolve()?.1.column_span)
    }

    #[zbus(property)]
    fn table(&self) -> fdo::Result<OwnedObjectAddress> {
        Ok(self.0.address(self.resolve()?.0.id))
    }

    fn get_row_column_span(&self) -> fdo::Result<(bool, i32, i32, i32, i32)> {
        let (_, cell) = self.resolve()?;
        Ok((
            true,
            number(cell.row)?,
            number(cell.column)?,
            number(cell.row_span)?,
            number(cell.column_span)?,
        ))
    }

    fn get_column_header_cells(&self) -> fdo::Result<Vec<OwnedObjectAddress>> {
        let (table, cell) = self.resolve()?;
        Ok(table
            .column_headers
            .range(cell.column..cell.column + cell.column_span)
            .map(|(_, header)| self.0.address(header.id))
            .collect())
    }

    fn get_row_header_cells(&self) -> fdo::Result<Vec<OwnedObjectAddress>> {
        let (table, cell) = self.resolve()?;
        Ok(table
            .row_headers
            .range(cell.row..cell.row + cell.row_span)
            .map(|(_, header)| self.0.address(header.id))
            .collect())
    }
}
