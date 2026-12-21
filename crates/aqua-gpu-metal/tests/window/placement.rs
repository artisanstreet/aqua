use aqua_gpu_metal::window::placement::{place, Axis, Frame, Request};
use aqua_graph::Extent;

fn request(clip: Option<[i32; 4]>, pivot: Option<[f32; 2]>, axis: Axis) -> Request {
    Request {
        origin: [20, 10],
        extent: Extent {
            width: 40,
            height: 30,
        },
        clip,
        pivot,
        scale: 2.0,
        parent_height: 100.0,
        axis,
    }
}

pub fn unclipped_layers_sit_at_their_origin_in_points() {
    let down = place(request(None, None, Axis::Down));
    assert_eq!(
        down.container,
        Frame {
            x: 10.0,
            y: 5.0,
            width: 20.0,
            height: 15.0
        }
    );
    assert_eq!(
        down.content,
        Frame {
            x: 0.0,
            y: 0.0,
            width: 20.0,
            height: 15.0
        }
    );
    assert!(!down.masks);
    let up = place(request(None, None, Axis::Up));
    assert_eq!(up.container.y, 80.0, "bottom-left parents count from below");
    assert_eq!(up.content.y, 0.0);
    assert_eq!(down.turn, -up.turn, "a turn keeps its screen direction");
}

pub fn clipped_layers_mask_and_offset_their_content() {
    let clip = Some([10, 0, 50, 40]);
    let down = place(request(clip, Some([10.0, 6.0]), Axis::Down));
    assert!(down.masks);
    assert_eq!(
        down.container,
        Frame {
            x: 5.0,
            y: 0.0,
            width: 20.0,
            height: 20.0
        }
    );
    assert_eq!((down.content.x, down.content.y), (5.0, 5.0));
    assert_eq!(down.anchor, [0.25, 0.2]);
    let up = place(request(clip, Some([10.0, 6.0]), Axis::Up));
    assert_eq!(up.container.y, 80.0);
    assert_eq!((up.content.x, up.content.y), (5.0, 0.0));
    assert_eq!(up.anchor, [0.25, 0.8], "the pivot is measured from the top");
}
