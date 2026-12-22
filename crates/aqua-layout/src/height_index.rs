use std::iter::FusedIterator;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowRange {
    pub start: usize,
    pub end: usize,
}

impl RowRange {
    #[must_use]
    pub fn empty(at: usize) -> Self {
        Self { start: at, end: at }
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.end.saturating_sub(self.start)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.end <= self.start
    }

    #[must_use]
    pub fn contains(&self, index: usize) -> bool {
        index >= self.start && index < self.end
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RowSlot(u32);

#[derive(Debug, Clone)]
struct Node<R> {
    row: R,
    extent: f64,
    sum: f64,
    count: usize,
    left: Option<RowSlot>,
    right: Option<RowSlot>,
    parent: Option<RowSlot>,
}

const HEAVY: usize = 3;
const SINGLE_ROTATION: usize = 2;

#[derive(Debug, Clone)]
pub struct HeightIndex<R> {
    nodes: Vec<Option<Node<R>>>,
    vacant: Vec<RowSlot>,
    root: Option<RowSlot>,
    writes: u64,
}

impl<R> Default for HeightIndex<R> {
    fn default() -> Self {
        Self {
            nodes: Vec::new(),
            vacant: Vec::new(),
            root: None,
            writes: 0,
        }
    }
}

impl<R> FromIterator<(R, f64)> for HeightIndex<R> {
    fn from_iter<I: IntoIterator<Item = (R, f64)>>(rows: I) -> Self {
        let mut index = Self::default();
        index.insert(0, rows);
        index
    }
}

impl<R> HeightIndex<R> {
    #[must_use]
    pub fn len(&self) -> usize {
        self.count(self.root)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.root.is_none()
    }

    #[must_use]
    pub fn writes(&self) -> u64 {
        self.writes
    }

    #[must_use]
    pub fn total(&self) -> f64 {
        self.sum(self.root)
    }

    #[must_use]
    pub fn get(&self, slot: RowSlot) -> &R {
        &self.node(slot).row
    }

    pub fn get_mut(&mut self, slot: RowSlot) -> &mut R {
        &mut self.node_mut(slot).row
    }

    #[must_use]
    pub fn extent(&self, slot: RowSlot) -> f64 {
        self.node(slot).extent
    }

    pub fn set_extent(&mut self, slot: RowSlot, extent: f64) -> bool {
        if self.node(slot).extent == extent {
            return false;
        }
        self.writes += 1;
        self.node_mut(slot).extent = extent;
        let mut cursor = Some(slot);
        while let Some(at) = cursor {
            let node = self.node(at);
            let sum = self.sum(node.left) + node.extent + self.sum(node.right);
            cursor = node.parent;
            self.node_mut(at).sum = sum;
        }
        true
    }

    #[must_use]
    pub fn slot_at(&self, index: usize) -> Option<RowSlot> {
        let mut rest = index;
        let mut cursor = self.root;
        while let Some(at) = cursor {
            let node = self.node(at);
            let before = self.count(node.left);
            if rest < before {
                cursor = node.left;
            } else if rest == before {
                return Some(at);
            } else {
                rest -= before + 1;
                cursor = node.right;
            }
        }
        None
    }

    #[must_use]
    pub fn index_of(&self, slot: RowSlot) -> usize {
        let mut index = self.count(self.node(slot).left);
        let mut child = slot;
        while let Some(parent) = self.node(child).parent {
            let node = self.node(parent);
            if node.right == Some(child) {
                index += self.count(node.left) + 1;
            }
            child = parent;
        }
        index
    }

    #[must_use]
    pub fn prefix(&self, end: usize) -> f64 {
        let mut rest = end;
        let mut sum = 0.0;
        let mut cursor = self.root;
        while let Some(at) = cursor {
            let node = self.node(at);
            let before = self.count(node.left);
            if rest <= before {
                cursor = node.left;
            } else {
                sum += self.sum(node.left) + node.extent;
                rest -= before + 1;
                cursor = node.right;
            }
        }
        sum
    }

    #[must_use]
    pub fn index_at(&self, offset: f64, step: f64) -> usize {
        let mut index = 0;
        let mut top = 0.0;
        let mut cursor = self.root;
        while let Some(at) = cursor {
            let node = self.node(at);
            let before = self.count(node.left);
            let start = top + self.sum(node.left) + step * before as f64;
            if offset < start {
                cursor = node.left;
                continue;
            }
            let end = start + node.extent + step;
            if offset < end {
                return index + before;
            }
            index += before + 1;
            top = end;
            cursor = node.right;
        }
        index
    }

    #[must_use]
    pub fn partition_point(&self, precedes: impl Fn(&R) -> bool) -> usize {
        let mut index = 0;
        let mut cursor = self.root;
        while let Some(at) = cursor {
            let node = self.node(at);
            if precedes(&node.row) {
                index += self.count(node.left) + 1;
                cursor = node.right;
            } else {
                cursor = node.left;
            }
        }
        index
    }

    #[must_use]
    pub fn iter(&self) -> Rows<'_, R> {
        self.iter_from(0)
    }

    #[must_use]
    pub fn iter_from(&self, index: usize) -> Rows<'_, R> {
        Rows {
            index: self,
            next: self.slot_at(index),
        }
    }

    pub fn insert(&mut self, at: usize, rows: impl IntoIterator<Item = (R, f64)>) -> Vec<RowSlot> {
        assert!(
            at <= self.len(),
            "invariant: insertion point {at} lies within {} rows",
            self.len()
        );
        let slots: Vec<_> = rows
            .into_iter()
            .map(|(row, extent)| self.occupy(row, extent))
            .collect();
        let middle = self.build(&slots);
        let (left, right) = self.split(self.root, at);
        let left = self.concat(left, middle);
        let root = self.concat(left, right);
        self.set_root(root);
        slots
    }

    pub fn remove(&mut self, at: usize, count: usize) -> Vec<(RowSlot, R)> {
        assert!(
            at.checked_add(count).is_some_and(|end| end <= self.len()),
            "invariant: removed rows {at}+{count} lie within {} rows",
            self.len()
        );
        let (left, rest) = self.split(self.root, at);
        let (middle, right) = self.split(rest, count);
        let root = self.concat(left, right);
        self.set_root(root);
        let mut order = Vec::with_capacity(count);
        self.collect(middle, &mut order);
        order
            .into_iter()
            .map(|slot| {
                self.vacant.push(slot);
                let node = self.nodes[slot.0 as usize]
                    .take()
                    .expect("invariant: a removed row slot is occupied");
                (slot, node.row)
            })
            .collect()
    }

    fn node(&self, slot: RowSlot) -> &Node<R> {
        self.nodes[slot.0 as usize]
            .as_ref()
            .expect("invariant: a row slot is only used while its row exists")
    }

    fn node_mut(&mut self, slot: RowSlot) -> &mut Node<R> {
        self.nodes[slot.0 as usize]
            .as_mut()
            .expect("invariant: a row slot is only used while its row exists")
    }

    fn count(&self, slot: Option<RowSlot>) -> usize {
        slot.map_or(0, |slot| self.node(slot).count)
    }

    fn sum(&self, slot: Option<RowSlot>) -> f64 {
        slot.map_or(0.0, |slot| self.node(slot).sum)
    }

    fn children(&self, slot: RowSlot) -> (Option<RowSlot>, Option<RowSlot>) {
        let node = self.node(slot);
        (node.left, node.right)
    }

    fn occupy(&mut self, row: R, extent: f64) -> RowSlot {
        self.writes += 1;
        let node = Some(Node {
            row,
            extent,
            sum: extent,
            count: 1,
            left: None,
            right: None,
            parent: None,
        });
        match self.vacant.pop() {
            Some(slot) => {
                self.nodes[slot.0 as usize] = node;
                slot
            }
            None => {
                let slot = u32::try_from(self.nodes.len())
                    .expect("invariant: a collection addresses its rows with 32 bits");
                self.nodes.push(node);
                RowSlot(slot)
            }
        }
    }

    fn set_root(&mut self, root: Option<RowSlot>) {
        if let Some(root) = root {
            self.node_mut(root).parent = None;
        }
        self.root = root;
    }

    fn collect(&self, slot: Option<RowSlot>, out: &mut Vec<RowSlot>) {
        if let Some(slot) = slot {
            let (left, right) = self.children(slot);
            self.collect(left, out);
            out.push(slot);
            self.collect(right, out);
        }
    }

    fn build(&mut self, slots: &[RowSlot]) -> Option<RowSlot> {
        if slots.is_empty() {
            return None;
        }
        let middle = slots.len() / 2;
        let left = self.build(&slots[..middle]);
        let right = self.build(&slots[middle + 1..]);
        Some(self.tie(left, slots[middle], right))
    }

    fn tie(&mut self, left: Option<RowSlot>, at: RowSlot, right: Option<RowSlot>) -> RowSlot {
        let count = self.count(left) + 1 + self.count(right);
        let sum = self.sum(left) + self.node(at).extent + self.sum(right);
        for child in [left, right].into_iter().flatten() {
            self.node_mut(child).parent = Some(at);
        }
        let node = self.node_mut(at);
        node.count = count;
        node.sum = sum;
        node.left = left;
        node.right = right;
        at
    }

    fn balance(&mut self, left: Option<RowSlot>, at: RowSlot, right: Option<RowSlot>) -> RowSlot {
        let (before, after) = (self.count(left), self.count(right));
        match (left, right) {
            _ if before + after <= 1 => self.tie(left, at, right),
            (_, Some(heavy)) if after > HEAVY * before => {
                let (inner, outer) = self.children(heavy);
                match inner {
                    Some(pivot) if self.count(inner) >= SINGLE_ROTATION * self.count(outer) => {
                        let (near, far) = self.children(pivot);
                        let left = self.tie(left, at, near);
                        let right = self.tie(far, heavy, outer);
                        self.tie(Some(left), pivot, Some(right))
                    }
                    _ => {
                        let left = self.tie(left, at, inner);
                        self.tie(Some(left), heavy, outer)
                    }
                }
            }
            (Some(heavy), _) if before > HEAVY * after => {
                let (outer, inner) = self.children(heavy);
                match inner {
                    Some(pivot) if self.count(inner) >= SINGLE_ROTATION * self.count(outer) => {
                        let (far, near) = self.children(pivot);
                        let left = self.tie(outer, heavy, far);
                        let right = self.tie(near, at, right);
                        self.tie(Some(left), pivot, Some(right))
                    }
                    _ => {
                        let right = self.tie(inner, at, right);
                        self.tie(outer, heavy, Some(right))
                    }
                }
            }
            _ => self.tie(left, at, right),
        }
    }

    fn join(&mut self, left: Option<RowSlot>, at: RowSlot, right: Option<RowSlot>) -> RowSlot {
        let (before, after) = (self.count(left), self.count(right));
        match (left, right) {
            (_, Some(heavy)) if HEAVY * before < after => {
                let (inner, outer) = self.children(heavy);
                let inner = self.join(left, at, inner);
                self.balance(Some(inner), heavy, outer)
            }
            (Some(heavy), _) if HEAVY * after < before => {
                let (outer, inner) = self.children(heavy);
                let inner = self.join(inner, at, right);
                self.balance(outer, heavy, Some(inner))
            }
            _ => self.tie(left, at, right),
        }
    }

    fn take_first(&mut self, from: RowSlot) -> (RowSlot, Option<RowSlot>) {
        let (left, right) = self.children(from);
        match left {
            None => (from, right),
            Some(left) => {
                let (first, rest) = self.take_first(left);
                (first, Some(self.balance(rest, from, right)))
            }
        }
    }

    fn concat(&mut self, left: Option<RowSlot>, right: Option<RowSlot>) -> Option<RowSlot> {
        match right {
            None => left,
            Some(right) => {
                let (first, rest) = self.take_first(right);
                Some(self.join(left, first, rest))
            }
        }
    }

    fn split(&mut self, from: Option<RowSlot>, index: usize) -> (Option<RowSlot>, Option<RowSlot>) {
        let Some(at) = from else {
            return (None, None);
        };
        let (left, right) = self.children(at);
        let before = self.count(left);
        if index <= before {
            let (first, second) = self.split(left, index);
            (first, Some(self.join(second, at, right)))
        } else {
            let (first, second) = self.split(right, index - before - 1);
            (Some(self.join(left, at, first)), second)
        }
    }

    fn successor(&self, slot: RowSlot) -> Option<RowSlot> {
        if let Some(mut next) = self.node(slot).right {
            while let Some(left) = self.node(next).left {
                next = left;
            }
            return Some(next);
        }
        let mut child = slot;
        while let Some(parent) = self.node(child).parent {
            if self.node(parent).left == Some(child) {
                return Some(parent);
            }
            child = parent;
        }
        None
    }
}

pub struct Rows<'a, R> {
    index: &'a HeightIndex<R>,
    next: Option<RowSlot>,
}

impl<'a, R> Iterator for Rows<'a, R> {
    type Item = (RowSlot, &'a R);

    fn next(&mut self) -> Option<Self::Item> {
        let slot = self.next?;
        self.next = self.index.successor(slot);
        Some((slot, self.index.get(slot)))
    }
}

impl<R> FusedIterator for Rows<'_, R> {}
