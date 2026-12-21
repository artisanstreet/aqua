use aqua_core::id::RawId;
use aqua_core::{NodeId, Point, Rect, Size};
use aqua_ui::overlay::{
    Align, DismissPolicy, FocusControl, Modality, OverlayId, OverlayKind, OverlayRequest,
    OverlayService, Placement, PopupSurface, Presentation, Side,
};

struct NoFocus;

impl FocusControl for NoFocus {
    fn focused(&self) -> Option<NodeId> {
        None
    }

    fn set_focused(&mut self, _node: Option<NodeId>) {}
}

const WINDOW: Rect = Rect {
    x: 0.0,
    y: 0.0,
    w: 400.0,
    h: 300.0,
};

fn screen(below: f32) -> PopupSurface {
    PopupSurface::Native {
        screen: Rect::from_edges(-500.0, -400.0, 1000.0, 300.0 + below),
    }
}

fn open(service: &mut OverlayService, kind: OverlayKind, placement: Placement) -> OverlayId {
    service
        .open(
            &mut NoFocus,
            OverlayRequest {
                owner: NodeId::from_raw(RawId {
                    index: 1,
                    generation: 0,
                }),
                parent: None,
                kind,
                modality: Modality::NonModal,
                dismiss: DismissPolicy::LIGHT,
                anchor: Rect::from_origin_size(Point::new(300.0, 250.0), Size::new(80.0, 30.0)),
                size: Size::new(160.0, 200.0),
                placement,
                autofocus: None,
            },
        )
        .unwrap()
}

fn menu() -> Placement {
    Placement {
        align: Align::Start,
        ..Placement::below()
    }
}

#[test]
fn a_menu_at_the_window_edge_opens_past_it_when_the_screen_has_room() {
    let mut service = OverlayService::new(WINDOW);
    service.set_surface(screen(400.0));
    let id = open(&mut service, OverlayKind::Menu, menu());
    assert_eq!(
        service.bounds(id),
        Some(Rect::from_origin_size(
            Point::new(300.0, 284.0),
            Size::new(160.0, 200.0)
        ))
    );
    assert_eq!(service.presentation(id), Some(Presentation::Detached));
}

#[test]
fn a_menu_flips_and_shifts_at_the_screen_edge_instead_of_the_window_edge() {
    let mut service = OverlayService::new(WINDOW);
    service.set_surface(PopupSurface::Native {
        screen: Rect::from_edges(-500.0, -400.0, 420.0, 320.0),
    });
    let id = open(&mut service, OverlayKind::Menu, menu());
    let bounds = service.bounds(id).unwrap();
    assert_eq!(service.side_used(id), Some(Side::Above));
    assert_eq!(bounds.right(), 412.0);
    assert_eq!(service.presentation(id), Some(Presentation::Detached));
}

#[test]
fn a_menu_that_fits_and_every_dialog_stay_in_the_window() {
    let mut service = OverlayService::new(WINDOW);
    service.set_surface(screen(400.0));
    let dialog = open(
        &mut service,
        OverlayKind::Dialog,
        Placement::centered_dialog(),
    );
    assert_eq!(service.presentation(dialog), Some(Presentation::InWindow));
    let fits = open(&mut service, OverlayKind::Menu, menu());
    service.reposition(
        fits,
        Rect::from_origin_size(Point::new(20.0, 10.0), Size::new(80.0, 30.0)),
    );
    assert_eq!(service.presentation(fits), Some(Presentation::InWindow));
}

#[test]
fn an_area_the_app_reserved_still_bounds_menus_on_that_side() {
    let mut service = OverlayService::new(WINDOW);
    service.set_surface(screen(400.0));
    service.set_areas(Rect::from_edges(0.0, 0.0, 400.0, 280.0), None);
    let id = open(&mut service, OverlayKind::Menu, menu());
    assert_eq!(service.side_used(id), Some(Side::Above));
    assert!(service.bounds(id).unwrap().right() > WINDOW.right());
}

#[test]
fn without_native_popups_menus_stay_inside_the_window() {
    let mut service = OverlayService::new(WINDOW);
    let id = open(&mut service, OverlayKind::Menu, menu());
    let bounds = service.bounds(id).unwrap();
    assert!(bounds.right() <= WINDOW.right() && bounds.bottom() <= WINDOW.bottom());
    assert_eq!(service.presentation(id), Some(Presentation::InWindow));
}

#[test]
fn the_compositor_can_position_an_overflowing_popover_but_respects_reserved_edges() {
    let mut service = OverlayService::new(WINDOW);
    service.set_surface(PopupSurface::Compositor);
    let id = open(&mut service, OverlayKind::Popover, menu());
    assert_eq!(service.presentation(id), Some(Presentation::Detached));
    let safe = Rect::from_edges(0.0, 0.0, 380.0, 280.0);
    service.set_areas(safe, None);
    let bounds = service
        .reposition(id, Rect::from_edges(260.0, 230.0, 340.0, 260.0))
        .unwrap();
    assert!(bounds.right() <= safe.right() && bounds.bottom() < 230.0);
    assert_eq!(service.presentation(id), Some(Presentation::InWindow));
}
