#![cfg(not(target_arch = "wasm32"))]

use aqua::render::persist::{prewarm_styles, start_text_services};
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
