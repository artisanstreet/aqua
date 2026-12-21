use super::*;
use accesskit::TextDirection;

pub(super) enum Movement {
    Keep,
    Fraction(f64),
    Pages(f64),
}

impl Movement {
    pub(super) fn amount(amount: ScrollAmount) -> Result<Self> {
        match amount {
            ScrollAmount_NoAmount => Ok(Self::Keep),
            ScrollAmount_LargeDecrement => Ok(Self::Pages(-1.0)),
            ScrollAmount_SmallDecrement => Ok(Self::Pages(-0.1)),
            ScrollAmount_SmallIncrement => Ok(Self::Pages(0.1)),
            ScrollAmount_LargeIncrement => Ok(Self::Pages(1.0)),
            _ => Err(invalid_arg()),
        }
    }

    pub(super) fn percent(value: f64) -> Result<Self> {
        if value == UIA_ScrollPatternNoScroll {
            Ok(Self::Keep)
        } else if (0.0..=100.0).contains(&value) {
            Ok(Self::Fraction(value / 100.0))
        } else {
            Err(invalid_arg())
        }
    }
}

struct Axis {
    offset: f64,
    minimum: f64,
    maximum: f64,
    viewport: f64,
    reversed: bool,
}

impl Axis {
    fn horizontal(node: NodeRef<'_>) -> Option<Self> {
        Self::new(
            node.scroll_x()?,
            node.scroll_x_min()?,
            node.scroll_x_max()?,
            node.raw_bounds()?.width(),
            node.data().text_direction() == Some(TextDirection::RightToLeft),
        )
    }

    fn vertical(node: NodeRef<'_>) -> Option<Self> {
        Self::new(
            node.scroll_y()?,
            node.scroll_y_min()?,
            node.scroll_y_max()?,
            node.raw_bounds()?.height(),
            node.data().text_direction() == Some(TextDirection::BottomToTop),
        )
    }

    fn new(offset: f64, minimum: f64, maximum: f64, viewport: f64, reversed: bool) -> Option<Self> {
        if !offset.is_finite()
            || !(maximum - minimum).is_finite()
            || maximum <= minimum
            || !viewport.is_finite()
            || viewport <= 0.0
        {
            return None;
        }
        Some(Self {
            offset: offset.clamp(minimum, maximum),
            minimum,
            maximum,
            viewport,
            reversed,
        })
    }

    fn percent(self) -> f64 {
        let position = if self.reversed {
            self.maximum - self.offset
        } else {
            self.offset - self.minimum
        };
        position / (self.maximum - self.minimum) * 100.0
    }

    fn view_size(self) -> f64 {
        self.viewport / (self.viewport + (self.maximum - self.minimum)) * 100.0
    }

    fn destination(axis: Option<Self>, movement: Movement, current: f64) -> Result<f64> {
        match movement {
            Movement::Keep if current.is_finite() => Ok(current),
            Movement::Keep => Err(invalid_operation()),
            Movement::Fraction(fraction) => {
                let axis = axis.ok_or_else(invalid_operation)?;
                let offset = (axis.maximum - axis.minimum) * fraction;
                Ok(if axis.reversed {
                    axis.maximum - offset
                } else {
                    axis.minimum + offset
                })
            }
            Movement::Pages(pages) => {
                let axis = axis.ok_or_else(invalid_operation)?;
                let step = if axis.reversed { -pages } else { pages };
                Ok((axis.offset + axis.viewport * step).clamp(axis.minimum, axis.maximum))
            }
        }
    }
}

impl NodeWrapper<'_> {
    pub(super) fn is_scrollable(&self) -> bool {
        self.node.supports_action(Action::SetScrollOffset, &filter)
            && (self.horizontally_scrollable() || self.vertically_scrollable())
    }

    pub(super) fn horizontally_scrollable(&self) -> bool {
        Axis::horizontal(*self.node).is_some()
    }

    pub(super) fn vertically_scrollable(&self) -> bool {
        Axis::vertical(*self.node).is_some()
    }

    pub(super) fn horizontal_percent(&self) -> f64 {
        Axis::horizontal(*self.node).map_or(UIA_ScrollPatternNoScroll, Axis::percent)
    }

    pub(super) fn vertical_percent(&self) -> f64 {
        Axis::vertical(*self.node).map_or(UIA_ScrollPatternNoScroll, Axis::percent)
    }

    pub(super) fn horizontal_view_size(&self) -> f64 {
        Axis::horizontal(*self.node).map_or(100.0, Axis::view_size)
    }

    pub(super) fn vertical_view_size(&self) -> f64 {
        Axis::vertical(*self.node).map_or(100.0, Axis::view_size)
    }
}

impl PlatformNode {
    pub(super) fn scroll(&self, x: Movement, y: Movement) -> Result<()> {
        self.do_complex_action(|node, target_node, target_tree| {
            if node.is_disabled() {
                return Err(element_not_enabled());
            }
            if !node.supports_action(Action::SetScrollOffset, &filter) {
                return Err(invalid_operation());
            }
            let current = Point::new(
                node.scroll_x().unwrap_or(0.0),
                node.scroll_y().unwrap_or(0.0),
            );
            let destination = Point::new(
                Axis::destination(Axis::horizontal(node), x, current.x)?,
                Axis::destination(Axis::vertical(node), y, current.y)?,
            );
            Ok((destination != current).then_some(ActionRequest {
                action: Action::SetScrollOffset,
                target_tree,
                target_node,
                data: Some(ActionData::SetScrollOffset(destination)),
            }))
        })
    }
}
