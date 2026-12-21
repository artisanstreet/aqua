use aqua_core::{PreeditClause, PreeditUnderline};
use objc2::runtime::AnyObject;
use objc2_foundation::{
    NSAttributedString, NSAttributedStringKey, NSDictionary, NSNumber, NSRange,
};

const WEIGHT: isize = 0x0f;
const THICK: isize = 0x02;
const DOUBLE: isize = 0x09;
const PATTERN: isize = 0x0f00;
const DOTS: isize = 0x0100;

pub type Attributes = NSDictionary<NSAttributedStringKey, AnyObject>;

pub fn underline_of(style: isize) -> PreeditUnderline {
    match (style & WEIGHT, style & PATTERN) {
        (0, 0) => PreeditUnderline::None,
        (THICK | DOUBLE, 0) => PreeditUnderline::Thick,
        (_, 0) => PreeditUnderline::Thin,
        (_, DOTS) => PreeditUnderline::Dotted,
        (_, _) => PreeditUnderline::Dashed,
    }
}

fn declared(attributes: &Attributes, key: &NSAttributedStringKey) -> Option<PreeditUnderline> {
    let style = attributes.objectForKey(key)?;
    style
        .downcast_ref::<NSNumber>()
        .map(|style| underline_of(style.as_isize()))
}

pub fn clauses(
    string: &NSAttributedString,
    key: &NSAttributedStringKey,
    segment: Option<&NSAttributedStringKey>,
) -> Vec<PreeditClause> {
    let text = string.string().to_string();
    let mut remaining = text.char_indices();
    let mut units = 0;
    let mut byte = 0;
    let mut at = 0;
    let mut styled = false;
    let mut clauses = Vec::new();
    let whole = NSRange::new(0, string.length());
    while at < whole.end() {
        let mut run = NSRange::new(at, 0);
        let attributes =
            unsafe { string.attributesAtIndex_longestEffectiveRange_inRange(at, &mut run, whole) };
        assert!(
            run.end() > at,
            "invariant: attributed string run covers index {at}"
        );
        at = run.end();
        let start = byte;
        while units < at {
            let Some((index, ch)) = remaining.next() else {
                break;
            };
            units += ch.len_utf16();
            byte = index + ch.len_utf8();
        }
        let underline = declared(&attributes, key).or_else(|| {
            segment
                .and_then(|key| attributes.objectForKey(key))
                .map(|_| PreeditUnderline::Thin)
        });
        styled |= underline.is_some();
        if byte > start {
            clauses.push(PreeditClause {
                range: start..byte,
                underline: underline.unwrap_or(PreeditUnderline::None),
            });
        }
    }
    match styled {
        true => clauses,
        false => Vec::new(),
    }
}

pub fn uniform(text: &str, style: &Attributes, key: &NSAttributedStringKey) -> Vec<PreeditClause> {
    declared(style, key)
        .map(|underline| PreeditClause {
            range: 0..text.len(),
            underline,
        })
        .into_iter()
        .collect()
}
