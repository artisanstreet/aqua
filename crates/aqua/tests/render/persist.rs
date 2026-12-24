#![cfg(not(target_arch = "wasm32"))]

use aqua::render::persist::{
    prewarm_styles, start_text_services, CacheWriter, SerializedPipelines,
};
use aqua_text::{SharedFonts, TextLayout, TextStyle};

#[test]
fn startup_loads_and_prewarms_the_system_faces_before_the_first_emoji_layout() {
    let fonts = SharedFonts::new_lazy();
    let worker = start_text_services(&fonts).expect("font workers start");
    let installed = worker.join().expect("the prewarm worker finishes");
    assert!(installed > 0);
    let mut manager = fonts.lock();
    assert!(manager.take_preload_error().is_none());
    assert!(manager.prewarm_jobs(&prewarm_styles()).is_empty());
    let before = manager.face_count();
    let mut layout = TextLayout::new();
    layout.set_text("A😀", &TextStyle::default());
    let result = layout.layout(&mut manager);
    let glyphs = &result.lines[0].glyphs;
    assert_ne!(glyphs[0].font_id, glyphs[1].font_id);
    assert!(glyphs.iter().all(|glyph| glyph.glyph_id != 0));
    assert_eq!(manager.face_count(), before);
}

fn unchanged() -> Option<Vec<u8>> {
    unreachable!("no pipeline was added since the last save")
}

#[test]
fn the_pipeline_cache_is_serialized_and_written_only_after_a_pipeline_was_added() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("aqua").join("pipelines.cache");
    let mut writer = CacheWriter::new(Some(path.clone()));
    let mut pipelines = SerializedPipelines::default();
    writer.save(pipelines.changed(0, unchanged));
    writer.flush();
    assert!(!path.exists());

    let blobs: Vec<Vec<u8>> = (1..=20u8).map(|blob| vec![blob; 4096]).collect();
    for (revision, blob) in (1..).zip(&blobs) {
        writer.save(pipelines.changed(revision, || Some(blob.clone())));
        writer.save(pipelines.changed(revision, unchanged));
    }
    drop(writer);
    assert_eq!(std::fs::read(&path).unwrap(), blobs[19]);
}

#[test]
fn a_cache_that_could_not_be_written_is_written_by_the_next_save() {
    let home = tempfile::tempdir().unwrap();
    let blocked = home.path().join("aqua");
    let path = blocked.join("pipelines.cache");
    std::fs::write(&blocked, b"in the way").unwrap();
    let mut writer = CacheWriter::new(Some(path.clone()));
    let mut pipelines = SerializedPipelines::default();
    writer.save(pipelines.changed(1, || Some(vec![7; 64])));
    writer.flush();
    assert!(!path.exists());

    std::fs::remove_file(&blocked).unwrap();
    writer.save(pipelines.changed(1, unchanged));
    writer.flush();
    assert_eq!(std::fs::read(&path).unwrap(), vec![7; 64]);

    std::fs::remove_file(&path).unwrap();
    writer.save(pipelines.changed(1, unchanged));
    drop(writer);
    assert!(!path.exists());
}
