use aqua_protocol::{Band, BarEdge, Bend, ControlBar, Fold, Posture};

#[test]
fn zooming_moves_the_bar_and_the_fold_with_the_page() {
    let device = Posture {
        bar: Some(ControlBar {
            edge: BarEdge::Right,
            width: 84.0,
            clear: Band {
                start: 124.0,
                end: 635.0,
            },
        }),
        fold: Some(Fold::Upright(
            Band {
                start: 455.0,
                end: 495.0,
            },
            Bend::Bent,
        )),
    };
    assert_eq!(
        device.scaled(0.5),
        Posture {
            bar: Some(ControlBar {
                edge: BarEdge::Right,
                width: 42.0,
                clear: Band {
                    start: 62.0,
                    end: 317.5,
                },
            }),
            fold: Some(Fold::Upright(
                Band {
                    start: 227.5,
                    end: 247.5,
                },
                Bend::Bent,
            )),
        }
    );
}

#[test]
fn controls_take_the_longest_stretch_the_camera_leaves() {
    let edge = Band {
        start: 0.0,
        end: 466.0,
    };
    let band = |start, end| Band { start, end };
    assert_eq!(edge.longest_clear_of(&[]), edge);
    assert_eq!(edge.longest_clear_of(&[band(0.0, 82.0)]), band(82.0, 466.0));
    assert_eq!(
        edge.longest_clear_of(&[band(384.0, 466.0)]),
        band(0.0, 384.0)
    );
    assert_eq!(
        edge.longest_clear_of(&[band(300.0, 340.0), band(-10.0, 60.0), band(40.0, 90.0)]),
        band(90.0, 300.0)
    );
    let hidden = edge.longest_clear_of(&[band(-5.0, 500.0)]);
    assert!(hidden.start.total_cmp(&hidden.end).is_eq());
}
