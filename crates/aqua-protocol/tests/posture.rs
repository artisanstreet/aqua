use aqua_protocol::{Band, BarEdge, Bend, ControlBar, Fold, Posture};

#[test]
fn zooming_moves_the_bar_and_the_fold_with_the_page() {
    let device = Posture {
        bar: Some(ControlBar {
            edge: BarEdge::Right,
            width: 84.0,
            clear_from: 124.0,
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
                clear_from: 62.0,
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
