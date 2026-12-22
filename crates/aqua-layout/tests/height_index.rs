use aqua_layout::height_index::HeightIndex;

struct Random(u64);

impl Random {
    fn next(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % below as u64) as usize
    }
}

fn assert_matches(index: &HeightIndex<u64>, expected: &[(u64, f64)], step: f64) {
    assert_eq!(index.len(), expected.len());
    let listed: Vec<_> = index.iter().map(|(_, row)| *row).collect();
    let wanted: Vec<_> = expected.iter().map(|(row, _)| *row).collect();
    assert_eq!(listed, wanted);
    let mut top = 0.0;
    for (at, (_, extent)) in expected.iter().enumerate() {
        assert_eq!(index.prefix(at) + step * at as f64, top, "top of row {at}");
        let slot = index.slot_at(at).unwrap();
        assert_eq!(index.index_of(slot), at);
        let stride = extent + step;
        if stride > 0.0 {
            assert_eq!(index.index_at(top, step), at, "top edge of row {at}");
            assert_eq!(index.index_at(top + stride * 0.5, step), at);
        }
        top += stride;
    }
    assert_eq!(index.total() + step * expected.len() as f64, top);
    assert_eq!(index.index_at(top, step), expected.len());
    assert_eq!(index.index_at(-1.0, step), 0);
}

#[test]
fn random_edits_match_a_list_built_from_scratch() {
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    let mut expected: Vec<(u64, f64)> = Vec::new();
    let mut index = HeightIndex::<u64>::default();
    let mut next = 0;
    for round in 0..600 {
        match random.next(4) {
            0 | 1 => {
                let at = random.next(expected.len() + 1);
                let count = random.next(if round % 50 == 0 { 400 } else { 6 });
                let rows: Vec<_> = (0..count)
                    .map(|_| {
                        next += 1;
                        (next, random.next(400) as f64 * 0.25)
                    })
                    .collect();
                index.insert(at, rows.iter().copied());
                expected.splice(at..at, rows);
            }
            2 if !expected.is_empty() => {
                let at = random.next(expected.len());
                let count = random.next((expected.len() - at).min(40) + 1);
                let removed: Vec<_> = index
                    .remove(at, count)
                    .into_iter()
                    .map(|(_, row)| row)
                    .collect();
                let wanted: Vec<_> = expected
                    .splice(at..at + count, [])
                    .map(|(row, _)| row)
                    .collect();
                assert_eq!(removed, wanted);
            }
            _ if !expected.is_empty() => {
                let at = random.next(expected.len());
                let extent = random.next(4000) as f64 * 0.125;
                index.set_extent(index.slot_at(at).unwrap(), extent);
                expected[at].1 = extent;
            }
            _ => {}
        }
        if round % 10 == 0 {
            assert_matches(&index, &expected, (round % 3) as f64 * 4.0);
        }
    }
    assert!(expected.len() > 100);
}

#[test]
fn slots_follow_their_row_through_edits_before_it() {
    let mut index: HeightIndex<u64> = (0..1000).map(|row| (row, 20.0)).collect();
    let followed = index.slot_at(700).unwrap();
    index.insert(3, (2000..2050).map(|row| (row, 10.0)));
    index.remove(100, 200);
    assert_eq!(*index.get(followed), 700);
    assert_eq!(index.index_of(followed), 550);
    assert_eq!(index.prefix(550), 500.0 * 20.0 + 50.0 * 10.0);
}

#[test]
fn an_edit_writes_only_the_rows_it_names() {
    let mut index: HeightIndex<u64> = (0..100_000).map(|row| (row, 24.0)).collect();
    let before = index.writes();
    index.insert(50_000, [(100_000, 30.0)]);
    index.set_extent(index.slot_at(10).unwrap(), 48.0);
    index.remove(7, 2);
    assert_eq!(index.writes() - before, 2);
}

#[test]
fn collapsed_rows_are_skipped_when_locating_an_offset() {
    let index: HeightIndex<u64> = [(0, 10.0), (1, 0.0), (2, 0.0), (3, 10.0)]
        .into_iter()
        .collect();
    assert_eq!(index.index_at(9.5, 0.0), 0);
    assert_eq!(index.index_at(10.0, 0.0), 3);
    assert_eq!(index.index_at(20.0, 0.0), 4);
}
