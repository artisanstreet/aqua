use crate::style::{Border, Paint};
use crate::tree::UiTree;
use aqua_core::{NodeId, Oklch};

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum ControlTheme {
    Light,
    #[default]
    Dark,
}

const fn neutral(lightness: f32) -> Oklch {
    Oklch::new(lightness, 0.0, 0.0)
}

impl ControlTheme {
    const fn tone(self, light: f32, dark: f32) -> Oklch {
        neutral(match self {
            Self::Light => light,
            Self::Dark => dark,
        })
    }

    pub const fn foreground(self) -> Oklch {
        self.tone(0.145, 0.985)
    }
    pub const fn background(self) -> Oklch {
        self.tone(1.0, 0.145)
    }
    pub const fn popover(self) -> Oklch {
        self.tone(1.0, 0.205)
    }
    pub const fn muted(self) -> Oklch {
        self.tone(0.97, 0.269)
    }
    pub const fn ring(self) -> Oklch {
        self.tone(0.45, 0.76)
    }
    pub const fn focus_ring(self) -> Border {
        Border {
            width: 3.0,
            color: self.ring(),
        }
    }
    pub const fn primary(self) -> Oklch {
        self.tone(0.205, 0.922)
    }
    pub const fn on_primary(self) -> Oklch {
        self.tone(0.985, 0.205)
    }
    pub const fn border(self) -> Oklch {
        self.tone(0.62, 0.58)
    }
    fn input(self) -> Oklch {
        self.tone(0.60, 0.62)
    }
    fn field(self) -> Oklch {
        match self {
            Self::Light => Oklch::TRANSPARENT,
            Self::Dark => Oklch::WHITE.with_alpha(0.045),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Button,
    Field,
    Check(bool),
    Label,
    Track,
    Progress,
    Thumb,
    Tabs,
    Tab(bool),
    Tooltip,
    Popup,
    Option,
    Row,
    Header,
    Slider,
}

#[derive(Clone, Copy)]
pub(crate) struct Skin {
    part: Part,
    pub(crate) fill: bool,
    border: bool,
}

impl Part {
    pub(crate) fn skin(self, paint: &Paint) -> Skin {
        Skin {
            part: self,
            fill: paint.fill.is_none() && paint.background_paint.is_none(),
            border: paint.border.is_none() && paint.hsla_border.is_none(),
        }
    }
}

impl Skin {
    pub(crate) fn is_checkbox(self) -> bool {
        self.part == Part::Label
    }

    pub(crate) fn interactive(self) -> bool {
        matches!(
            self.part,
            Part::Button
                | Part::Field
                | Part::Option
                | Part::Label
                | Part::Tab(_)
                | Part::Row
                | Part::Slider
        )
    }

    pub(crate) fn interact(
        self,
        theme: ControlTheme,
        state: crate::tree::interaction::InteractionState,
        paint: &mut Paint,
    ) {
        if self.fill {
            match self.part {
                Part::Button if state.hover_visible() || state.press_visible() => {
                    paint.fill = Some(theme.primary().with_alpha(0.8));
                }
                Part::Option if state.hover_visible() || state.focused => {
                    paint.fill = Some(theme.muted());
                }
                Part::Row if state.hover_visible() => {
                    paint.fill = Some(theme.muted().with_alpha(0.5))
                }
                _ => {}
            }
        }
        if self.border && state.focus_visible() && matches!(self.part, Part::Field) {
            paint.border = Some(Border {
                width: 1.0,
                color: theme.ring(),
            });
        }
        if state.disabled && paint.opacity.is_none() {
            paint.opacity = Some(0.5);
        }
    }

    pub(crate) fn ink(self, theme: ControlTheme) -> Option<Oklch> {
        match self.part {
            Part::Button if self.fill => Some(theme.on_primary()),
            Part::Tooltip if self.fill => Some(theme.background()),
            Part::Tab(false) if self.fill => Some(theme.foreground().with_alpha(0.6)),
            Part::Label | Part::Tabs | Part::Popup | Part::Option => Some(theme.foreground()),
            Part::Field if self.fill => Some(theme.foreground()),
            _ => None,
        }
    }

    pub(crate) fn apply(self, theme: ControlTheme, paint: &mut Paint) {
        use Part::*;
        if self.fill {
            paint.fill = match self.part {
                Button | Check(true) | Progress => Some(theme.primary()),
                Check(false) | Field => Some(theme.field()),
                Track | Tabs => Some(theme.muted()),
                Thumb => Some(Oklch::WHITE),
                Tab(true) if theme == ControlTheme::Light => Some(theme.background()),
                Tab(true) => Some(theme.field()),
                Tab(false) => None,
                Tooltip => Some(theme.foreground()),
                Popup => Some(theme.popover()),
                _ => paint.fill,
            };
        }
        if self.border {
            let color = match self.part {
                Field | Check(false) => theme.input(),
                Check(true) => theme.primary(),
                Thumb => theme.ring(),
                Tab(true) if theme == ControlTheme::Dark => theme.input(),
                Tab(_) => Oklch::TRANSPARENT,
                Header | Row => {
                    paint.border_widths = Some(aqua_core::Insets {
                        bottom: 1.0,
                        ..Default::default()
                    });
                    theme.border()
                }
                Popup => theme.border(),
                _ => return,
            };
            paint.border = Some(Border { width: 1.0, color });
        }
    }
}

impl UiTree {
    pub fn control_theme(&self) -> ControlTheme {
        self.control_theme
    }

    pub fn set_control_theme(&mut self, theme: ControlTheme) {
        if self.control_theme == theme {
            return;
        }
        self.control_theme = theme;
        if let Some(focused) = self.focused() {
            self.touch_paint(focused);
        }
        let entries: Vec<_> = self
            .control_skins
            .iter()
            .map(|(&id, &skin)| (id, skin))
            .collect();
        for (id, skin) in entries {
            self.apply_bound_style(id, |_, paint| skin.apply(theme, paint));
            if skin.part == Part::Check(true) {
                self.tint_check(id);
            }
        }
        if let Some(root) = self.root() {
            self.refresh_theme_colors(root);
        }
        for root in self.portal_roots_in_paint_order().to_vec() {
            self.refresh_theme_colors(root);
        }
    }

    pub(crate) fn tint_check(&mut self, id: NodeId) {
        if let Some(&mark) = self.get(id).and_then(|r| r.children.first()) {
            let color = self.control_theme.on_primary();
            self.set_canvas_painter(
                mark,
                Box::new(move |rect| crate::element::checkmark(rect, color)),
            );
        }
    }

    pub(crate) fn style_tab(&mut self, id: NodeId, selected: bool) {
        if let Some(skin) = self.control_skins.get_mut(&id)
            && matches!(skin.part, Part::Tab(_))
        {
            skin.part = Part::Tab(selected);
            let skin = *skin;
            let theme = self.control_theme;
            self.apply_bound_style(id, |_, paint| skin.apply(theme, paint));
            self.refresh_theme_colors(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::interaction::{InputModality, InteractionState};

    const WCAG_NON_TEXT_MIN: f32 = 3.0;

    fn srgb_to_linear(channel: f32) -> f32 {
        let c = channel.clamp(0.0, 1.0);
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }

    fn composite_over(fg: Oklch, bg_srgb: [f32; 3]) -> [f32; 3] {
        let [r, g, b, a] = fg.to_srgba();
        [
            r * a + bg_srgb[0] * (1.0 - a),
            g * a + bg_srgb[1] * (1.0 - a),
            b * a + bg_srgb[2] * (1.0 - a),
        ]
    }

    fn relative_luminance_srgb(rgb: [f32; 3]) -> f32 {
        0.2126 * srgb_to_linear(rgb[0])
            + 0.7152 * srgb_to_linear(rgb[1])
            + 0.0722 * srgb_to_linear(rgb[2])
    }

    fn contrast_ratio_srgb(a: [f32; 3], b: [f32; 3]) -> f32 {
        let la = relative_luminance_srgb(a);
        let lb = relative_luminance_srgb(b);
        let (lighter, darker) = if la >= lb { (la, lb) } else { (lb, la) };
        (lighter + 0.05) / (darker + 0.05)
    }

    fn opaque_srgb(color: Oklch) -> [f32; 3] {
        let [r, g, b, a] = color.to_srgba();
        assert_eq!(a, 1.0, "expected opaque surface color, got {color:?}");
        [r, g, b]
    }

    fn assert_non_text_contrast(label: &str, fg: Oklch, bg_srgb: [f32; 3]) {
        let rendered_fg = composite_over(fg, bg_srgb);
        let ratio = contrast_ratio_srgb(rendered_fg, bg_srgb);
        assert!(
            ratio >= WCAG_NON_TEXT_MIN,
            "{label} contrast ratio {ratio:.2}:1 is below {WCAG_NON_TEXT_MIN:.1}:1"
        );
    }

    #[test]
    fn control_theme_non_text_tokens_are_opaque_neutral_and_meet_wcag_aa() {
        for theme in [ControlTheme::Light, ControlTheme::Dark] {
            let focus = theme.focus_ring();
            assert_eq!(focus.width, 3.0);
            assert_eq!(focus.color, theme.ring());

            for (name, token) in [
                ("ring", theme.ring()),
                ("focus_ring", focus.color),
                ("input", theme.input()),
                ("border", theme.border()),
            ] {
                assert_eq!(token.alpha, 1.0, "{theme:?} {name} must be opaque");
                assert_eq!(token.c, 0.0, "{theme:?} {name} must have zero chroma");
            }

            let bg = opaque_srgb(theme.background());
            let popover = opaque_srgb(theme.popover());
            let muted = opaque_srgb(theme.muted());
            let field = composite_over(theme.field(), bg);

            for (surface_name, surface) in [
                ("background", bg),
                ("popover", popover),
                ("muted", muted),
                ("field", field),
            ] {
                assert_non_text_contrast(
                    &format!("{theme:?} focus_ring vs {surface_name}"),
                    focus.color,
                    surface,
                );
                assert_non_text_contrast(
                    &format!("{theme:?} ring vs {surface_name}"),
                    theme.ring(),
                    surface,
                );
                assert_non_text_contrast(
                    &format!("{theme:?} input vs {surface_name}"),
                    theme.input(),
                    surface,
                );
            }

            for (surface_name, surface) in [("background", bg), ("popover", popover)] {
                assert_non_text_contrast(
                    &format!("{theme:?} border vs {surface_name}"),
                    theme.border(),
                    surface,
                );
            }
        }
    }

    #[test]
    fn skin_control_borders_inherit_recalibrated_tokens_and_meet_wcag_aa() {
        let keyboard_focus = InteractionState {
            focused: true,
            focus_modality: InputModality::Keyboard,
            ..Default::default()
        };

        for theme in [ControlTheme::Light, ControlTheme::Dark] {
            let bg = opaque_srgb(theme.background());
            let popover = opaque_srgb(theme.popover());
            let muted = opaque_srgb(theme.muted());
            let field_surface = composite_over(theme.field(), bg);

            // Part::Field resting & focused borders.
            let mut field_paint = Paint::default();
            let field_skin = Part::Field.skin(&field_paint);
            field_skin.apply(theme, &mut field_paint);
            let resting_border = field_paint.border.expect("Part::Field resting border");
            assert_eq!(resting_border.color, theme.input());
            assert_non_text_contrast(
                &format!("{theme:?} Part::Field resting border vs background"),
                resting_border.color,
                bg,
            );
            assert_non_text_contrast(
                &format!("{theme:?} Part::Field resting border vs field"),
                resting_border.color,
                field_surface,
            );

            field_skin.interact(theme, keyboard_focus, &mut field_paint);
            let focused_border = field_paint.border.expect("Part::Field focused border");
            assert_eq!(focused_border.color, theme.ring());
            assert_non_text_contrast(
                &format!("{theme:?} Part::Field focused border vs background"),
                focused_border.color,
                bg,
            );
            assert_non_text_contrast(
                &format!("{theme:?} Part::Field focused border vs field"),
                focused_border.color,
                field_surface,
            );

            // Part::Check(false) border.
            let mut check_paint = Paint::default();
            Part::Check(false)
                .skin(&check_paint)
                .apply(theme, &mut check_paint);
            let check_border = check_paint.border.expect("Part::Check(false) border");
            assert_eq!(check_border.color, theme.input());
            assert_non_text_contrast(
                &format!("{theme:?} Part::Check(false) border vs background"),
                check_border.color,
                bg,
            );

            // Part::Thumb border against background and slider track (muted).
            let mut thumb_paint = Paint::default();
            Part::Thumb
                .skin(&thumb_paint)
                .apply(theme, &mut thumb_paint);
            let thumb_border = thumb_paint.border.expect("Part::Thumb border");
            assert_eq!(thumb_border.color, theme.ring());
            assert_non_text_contrast(
                &format!("{theme:?} Part::Thumb border vs background"),
                thumb_border.color,
                bg,
            );
            assert_non_text_contrast(
                &format!("{theme:?} Part::Thumb border vs track"),
                thumb_border.color,
                muted,
            );

            // Part::Popup, Part::Header, and Part::Row borders.
            for (part, surface_name, surface) in [
                (Part::Popup, "background", bg),
                (Part::Popup, "popover", popover),
                (Part::Header, "background", bg),
                (Part::Row, "background", bg),
            ] {
                let mut paint = Paint::default();
                part.skin(&paint).apply(theme, &mut paint);
                let border = paint.border.expect("part border");
                assert_eq!(border.color, theme.border());
                assert_non_text_contrast(
                    &format!("{theme:?} {part:?} border vs {surface_name}"),
                    border.color,
                    surface,
                );
            }
        }
    }
}
