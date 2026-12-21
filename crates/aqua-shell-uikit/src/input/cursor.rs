use objc2::rc::Retained;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::MainThreadMarker;
use objc2_ui_kit::{UIAxis, UIBezierPath, UIPointerShape, UIPointerStyle};

use crate::model::cursor::{self, PointerShape};

const BEAM_LENGTH: f64 = 20.0;

fn polygon(points: &[(f64, f64)]) -> Retained<UIBezierPath> {
    let path = UIBezierPath::bezierPath();
    if let Some(((x, y), rest)) = points.split_first() {
        path.moveToPoint(CGPoint::new(*x, *y));
        for (x, y) in rest {
            path.addLineToPoint(CGPoint::new(*x, *y));
        }
        path.closePath();
    }
    path
}

fn crossed(shape: impl Fn(f64) -> Vec<(f64, f64)>) -> Retained<UIBezierPath> {
    let path = polygon(&shape(0.0));
    path.appendPath(&polygon(&shape(90.0)));
    path
}

fn circle(radius: f64) -> Retained<UIBezierPath> {
    UIBezierPath::bezierPathWithOvalInRect(CGRect::new(
        CGPoint::new(-radius, -radius),
        CGSize::new(radius * 2.0, radius * 2.0),
    ))
}

fn barred() -> Retained<UIBezierPath> {
    let (outer, inner) = cursor::ring();
    let path = circle(outer);
    path.appendPath(&circle(inner).bezierPathByReversingPath());
    path.appendPath(&polygon(&cursor::bar(45.0)));
    path
}

pub(crate) fn style(shape: PointerShape, mtm: MainThreadMarker) -> Retained<UIPointerStyle> {
    let shape = match shape {
        PointerShape::System => return UIPointerStyle::systemPointerStyle(mtm),
        PointerShape::Hidden => return UIPointerStyle::hiddenPointerStyle(mtm),
        PointerShape::TextBeam => {
            UIPointerShape::beamWithPreferredLength_axis(BEAM_LENGTH, UIAxis::Vertical, mtm)
        }
        PointerShape::Arrows { clockwise_degrees } => {
            UIPointerShape::shapeWithPath(&polygon(&cursor::double_arrow(clockwise_degrees)), mtm)
        }
        PointerShape::FourArrows => {
            UIPointerShape::shapeWithPath(&crossed(cursor::double_arrow), mtm)
        }
        PointerShape::Cross => UIPointerShape::shapeWithPath(&crossed(cursor::bar), mtm),
        PointerShape::Barred => UIPointerShape::shapeWithPath(&barred(), mtm),
    };
    UIPointerStyle::styleWithShape_constrainedAxes(&shape, UIAxis::Neither)
}
