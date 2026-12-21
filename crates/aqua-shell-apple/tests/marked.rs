#![cfg(target_vendor = "apple")]

use aqua_core::{PreeditClause, PreeditUnderline};
use aqua_shell_apple::marked;
use objc2::AnyThread;
use objc2_foundation::{NSMutableAttributedString, NSNumber, NSRange, NSString};

#[test]
fn marked_segments_and_underline_runs_use_utf8_ranges_across_surrogates() {
    let text = NSMutableAttributedString::initWithString(
        NSMutableAttributedString::alloc(),
        &NSString::from_str("か😀な"),
    );
    let style = NSString::from_str("NSUnderline");
    let segment = NSString::from_str("NSMarkedClauseSegment");
    unsafe {
        text.addAttribute_value_range(&segment, &NSNumber::new_i32(1), NSRange::new(0, 1));
        text.addAttribute_value_range(&style, &NSNumber::new_i32(2), NSRange::new(1, 2));
        text.addAttribute_value_range(&style, &NSNumber::new_i32(0x101), NSRange::new(3, 1));
    }
    assert_eq!(
        marked::clauses(&text, &style, Some(&segment)),
        [
            PreeditClause {
                range: 0..3,
                underline: PreeditUnderline::Thin
            },
            PreeditClause {
                range: 3..7,
                underline: PreeditUnderline::Thick
            },
            PreeditClause {
                range: 7..10,
                underline: PreeditUnderline::Dotted
            },
        ]
    );
}
