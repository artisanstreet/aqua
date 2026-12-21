use aqua_text::navigation::WordBehavior;
use aqua_text::TextModel;

#[test]
fn word_movement_skips_spaces_or_stops_at_word_ends() {
    let model = TextModel::new("hello world  foo");
    let skip = |at| model.next_word(at, WordBehavior::SkipSpaces);
    assert_eq!(skip(0), 6);
    assert_eq!(skip(5), 6);
    assert_eq!(skip(6), 13);
    let stop = |at| model.next_word(at, WordBehavior::StopAtWordEnd);
    assert_eq!(stop(0), 5);
    assert_eq!(stop(5), 11);
    assert_eq!(stop(11), 16);
    assert_eq!(model.prev_word(11), 6);
    assert_eq!(model.prev_word(6), 0);
    assert_eq!(stop(model.len_bytes()), model.len_bytes());
}
