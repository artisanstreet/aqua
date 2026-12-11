use aqua_text::optical::tracking_at;

const SF_SIZES: [f32; 6] = [9.0, 10.0, 11.0, 12.0, 13.0, 14.0];
const SF_NORMAL: [i16; 6] = [38, 24, 12, 0, -12, -22];

#[test]
fn tracking_reads_the_entry_for_an_exact_size() {
    assert_eq!(tracking_at(&SF_SIZES, &SF_NORMAL, 13.0), -12.0);
}

#[test]
fn tracking_interpolates_between_table_sizes() {
    assert_eq!(tracking_at(&SF_SIZES, &SF_NORMAL, 12.5), -6.0);
}

#[test]
fn tracking_holds_the_nearest_end_outside_the_table() {
    assert_eq!(tracking_at(&SF_SIZES, &SF_NORMAL, 6.0), 38.0);
    assert_eq!(tracking_at(&SF_SIZES, &SF_NORMAL, 72.0), -22.0);
}
