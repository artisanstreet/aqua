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
        self.tone(0.708, 0.556)
    }
    pub const fn focus_ring(self) -> Border {
        Border {
            width: 3.0,
            color: self.ring().with_alpha(0.5),
        }
    }
    pub const fn primary(self) -> Oklch {
        self.tone(0.205, 0.922)
    }
    pub const fn on_primary(self) -> Oklch {
        self.tone(0.985, 0.205)
    }
    pub const fn border(self) -> Oklch {
        match self {
            Self::Light => neutral(0.922),
            Self::Dark => Oklch::WHITE.with_alpha(0.10),
        }
    }
    fn input(self) -> Oklch {
        match self {
            Self::Light => neutral(0.922),
            Self::Dark => Oklch::WHITE.with_alpha(0.15),
        }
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
