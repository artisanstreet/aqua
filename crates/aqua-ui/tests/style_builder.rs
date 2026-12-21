//! Style-builder integration tests (style-only surface).
//!
//! These exercise the canonical `Style` API exactly as peer crates
//! (element/facade) consume it: builder chains, ordered compose over
//! fixed arrays, `apply_to` onto the resolved pair, and typography
//! metadata for element inheritance.

use aqua_core::{Insets, Oklch};
use aqua_ui::style::{auto, pct, px, LayoutStyle, Paint, Radius, Spacing, Style, Typography};

#[test]
fn agreed_chain_compiles_and_resolves() {
    let s = Style::new()
        .width(px(120.0))
        .height(pct(50.0))
        .padding(px(8.0))
        .radius(px(6.0))
        .background(Oklch::WHITE)
        .text_color(Oklch::BLACK);
    let mut layout = LayoutStyle::default();
    let mut paint = Paint::default();
    s.apply_to(&mut layout, &mut paint);
    assert_eq!(layout.padding.fixed(), Some(Insets::uniform(8.0)));
    assert_eq!(paint.radius, Radius::Px(6.0));
    assert_eq!(paint.fill, Some(Oklch::WHITE));
}

#[test]
fn fixed_array_compose_later_wins_per_field() {
    let theme = Style::new()
        .background(Oklch::WHITE)
        .font_size(12.0)
        .gap(4.0);
    let local = Style::new().font_size(18.0);
    let clear = Style::new().clear_background();
    // Borrowed fixed array — the documented compose shape.
    let arr = [theme, local, clear];
    let composed = Style::compose(&arr);
    let typo: Typography = composed.resolve_typography();
    assert_eq!(typo.font_size, 18.0);
    assert_eq!(composed.resolve_paint().fill, None);
    assert_eq!(composed.resolve_layout().gap, Spacing::Px(4.0));
}

#[test]
fn apply_to_preserves_unset_targets() {
    let mut layout = LayoutStyle {
        gap: Spacing::Px(11.0),
        ..Default::default()
    };
    let mut paint = Paint {
        radius: Radius::Px(3.0),
        ..Default::default()
    };
    Style::new()
        .width(px(64.0))
        .apply_to(&mut layout, &mut paint);
    assert_eq!(layout.gap, Spacing::Px(11.0));
    assert_eq!(paint.radius, Radius::Px(3.0));
}

#[test]
fn typography_defaults_match_textcontent_label() {
    let t = Style::new().resolve_typography();
    assert_eq!(t.font_size, 14.0);
    assert_eq!(t.color, Oklch::WHITE);
    assert!(!t.wrap);

    // apply_typography targets tree TextContent-shaped fields.
    let s = Style::new().font_size(20.0).text_wrap(true);
    let (mut fs, mut color, mut wrap) = (14.0, Oklch::WHITE, false);
    s.apply_typography(&mut fs, &mut color, &mut wrap);
    assert_eq!((fs, wrap), (20.0, true));
    assert_eq!(color, Oklch::WHITE); // unset -> preserved
}

#[test]
fn widths_accept_px_pct_and_auto_lengths() {
    use aqua_ui::style::Length;
    let a = Style::new().width(px(10.0)).resolve_layout();
    assert_eq!(a.width, aqua_ui::style::Extent::Length(Length::Px(10.0)));
    let b = Style::new().width(pct(50.0)).resolve_layout();
    assert_eq!(b.width, aqua_ui::style::Extent::Length(Length::Pct(50.0)));
    let c = Style::new().width(auto()).resolve_layout();
    assert_eq!(c.width, aqua_ui::style::Extent::Length(Length::Auto));
    // Bare numbers are NOT accepted: exact Length keeps units unambiguous
    // (element builders keep their own Into-based ergonomics).
}

#[test]
fn merge_with_builder_form_chains() {
    let s = Style::new()
        .width(px(50.0))
        .with(&Style::new().height(px(60.0)))
        .with(&Style::new().clip(true));
    let layout = s.resolve_layout();
    assert_eq!(
        layout.height,
        aqua_ui::style::Extent::Length(aqua_ui::style::Length::Px(60.0))
    );
    assert!(s.resolve_paint().clip);
}

#[test]
fn shadow_styles_replace_and_clear_legacy_and_stack_forms_in_order() {
    use aqua_core::Oklch;
    use aqua_ui::style::{ShadowLayer, Style};
    let layer = ShadowLayer {
        dx: 1.0,
        dy: 2.0,
        blur: 3.0,
        spread: -1.0,
        inset: true,
        color: Oklch::BLACK,
    };
    let stack = Style::new().shadows(vec![layer]);
    let legacy = Style::new().shadow_of(0.0, 1.0, 2.0, Oklch::WHITE);
    let mut style = legacy.clone();
    style.merge(&stack);
    let paint = style.resolve_paint();
    assert_eq!(paint.shadows, vec![layer]);
    assert!(paint.shadow.is_none());
    style.merge(&legacy);
    let paint = style.resolve_paint();
    assert!(paint.shadows.is_empty());
    assert!(paint.shadow.is_some());
    let paint = Style::new()
        .shadows(vec![layer])
        .clear_shadow()
        .resolve_paint();
    assert!(paint.shadows.is_empty());
    assert!(paint.shadow.is_none());
}

#[test]
fn source_background_preserves_float_gradient_and_overrides_legacy_fill() {
    use aqua_core::{BackgroundPaint, BackgroundStop, GradientColorSpace, Hsla, Oklch};
    use aqua_ui::style::Style;
    let source = BackgroundPaint::LinearGradient {
        angle: 137.25,
        color_space: GradientColorSpace::Oklab,
        stops: [
            BackgroundStop {
                percentage: 0.125,
                color: Hsla {
                    h: 0.123456,
                    s: 0.654321,
                    l: 0.234567,
                    a: 0.876543,
                },
            },
            BackgroundStop {
                percentage: 0.875,
                color: Hsla {
                    h: 0.876543,
                    s: 0.345678,
                    l: 0.765432,
                    a: 0.345678,
                },
            },
        ],
    };
    let mut style = Style::new().background(Oklch::WHITE);
    style.merge(&Style::new().background_paint(source));
    let paint = style.resolve_paint();
    assert_eq!(paint.background_paint, Some(source));
    assert_eq!(paint.fill, None);
    style.merge(&Style::new().background(Oklch::BLACK));
    let paint = style.resolve_paint();
    assert_eq!(paint.background_paint, None);
    assert_eq!(paint.fill, Some(Oklch::BLACK));
}

#[test]
fn source_shadow_stack_preserves_float_colors_and_obeys_style_replacement() {
    use aqua_core::Hsla;
    use aqua_ui::style::HslaShadowLayer;
    let color = Hsla {
        h: 0.137,
        s: 0.473,
        l: 0.291,
        a: 0.317,
    };
    let outer = HslaShadowLayer {
        dx: 1.0,
        dy: 2.0,
        blur: 6.0,
        spread: -1.0,
        inset: false,
        color,
    };
    let inner = HslaShadowLayer {
        inset: true,
        ..outer
    };
    let mut style = Style::new().hsla_shadows(vec![outer, inner]);
    let paint = style.resolve_paint();
    assert_eq!(paint.hsla_shadows, vec![outer, inner]);
    style.merge(&Style::new().shadow_of(0.0, 1.0, 2.0, Oklch::BLACK));
    let paint = style.resolve_paint();
    assert!(paint.hsla_shadows.is_empty());
    assert!(paint.shadow.is_some());
    style.merge(&Style::new().hsla_shadows(vec![inner, outer]));
    let paint = style.resolve_paint();
    assert_eq!(paint.hsla_shadows, vec![inner, outer]);
    assert!(paint.shadow.is_none());
}
