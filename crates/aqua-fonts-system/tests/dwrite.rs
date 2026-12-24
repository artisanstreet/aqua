#![cfg(windows)]

use aqua_fonts_system::{FontDatabase, Generic, Query, Stretch, Style, Weight};
use skrifa::{FontRef, MetadataProvider};

fn regular(family: &str) -> Query<'_> {
    Query {
        family,
        weight: Weight(400),
        stretch: Stretch::NORMAL,
        style: Style::Normal,
    }
}

#[test]
fn directwrite_maps_surrogate_pairs_to_a_face_that_covers_the_character() {
    let mut database = FontDatabase::system();
    let mapped = database.map_characters("😀", "en-US", regular("Arial"));
    assert!(database.take_direct_write_error().is_none());
    let face = mapped.expect("DirectWrite maps the entire surrogate pair");
    let bytes = database.face_bytes(face).unwrap();
    assert!(FontRef::from_index(bytes.bytes(), bytes.index())
        .unwrap()
        .charmap()
        .map('😀')
        .is_some());
    let aliases = database.configured_families(Generic::Emoji);
    let known = database.face(face).unwrap();
    assert!(known.families.iter().any(|name| aliases.contains(name)));
}

#[test]
fn requested_weight_survives_mapping_and_loading_an_unseen_family() {
    let mut database = FontDatabase::empty();
    let mut query = regular("Arial");
    query.weight = Weight(700);
    let mapped = database.map_characters("A", "de-DE", query).unwrap();
    assert_eq!(database.query(&query), Some(mapped));
    assert!(database.face(mapped).unwrap().weight.0 >= 600);
    let count = database.face_count();
    assert_eq!(database.map_characters("A", "de-DE", query), Some(mapped));
    assert_eq!(database.face_count(), count);
}
