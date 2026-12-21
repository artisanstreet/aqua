use std::cell::{Cell, OnceCell, RefCell};

use aqua_core::{EditMenu, NamedKey, Point, PointerButton};
use aqua_protocol::WindowId;
use aqua_shell_apple::looping::callback_done;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, ProtocolObject, Sel};
use objc2::{define_class, msg_send, sel, ClassType, DefinedClass, MainThreadOnly};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{MainThreadMarker, NSArray, NSObjectProtocol, NSSet};
use objc2_quartz_core::{CADisplayLink, CAMetalLayer};
use objc2_ui_kit::{
    UIDragInteraction, UIDragInteractionDelegate, UIDragItem, UIDragSession, UIDropInteraction,
    UIDropInteractionDelegate, UIDropOperation, UIDropProposal, UIDropSession,
    UIEditMenuConfiguration, UIEditMenuInteraction, UIEditMenuInteractionDelegate, UIEvent,
    UIGestureRecognizer, UIGestureRecognizerDelegate, UIHoverGestureRecognizer, UIInteraction,
    UIPanGestureRecognizer, UIPinchGestureRecognizer, UIPointerInteraction,
    UIPointerInteractionDelegate, UIPointerRegion, UIPointerStyle, UIPress, UIPressesEvent,
    UIResponder, UIResponderStandardEditActions, UIRotationGestureRecognizer, UIScrollTypeMask,
    UITargetedDragPreview, UITouch, UITraitCollection, UIView,
};

use crate::input::{cursor, drop, keyboard, pointer, touch};
use crate::model::cursor::PointerShape;
use crate::state::SharedAccess;

const MENU_CLEARANCE: f64 = 22.0;

pub(crate) struct Ivars {
    window: WindowId,
    contacts: RefCell<Vec<u64>>,
    edit_menu: Cell<Option<(Point, EditMenu)>>,
    menu_interaction: OnceCell<Retained<UIEditMenuInteraction>>,
    pressed_button: Cell<PointerButton>,
    coasting: RefCell<Option<pointer::Coasting>>,
    pointer_shape: Cell<PointerShape>,
    pointer_interaction: OnceCell<Retained<UIPointerInteraction>>,
    drop_interaction: OnceCell<Retained<UIDropInteraction>>,
    drag_source: crate::drag_out::Source,
}

define_class!(
    #[unsafe(super(UIView, UIResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AquaView"]
    #[ivars = Ivars]
    pub(crate) struct AquaView;

    unsafe impl NSObjectProtocol for AquaView {}

    impl AquaView {
        #[unsafe(method(layerClass))]
        fn layer_class() -> &'static AnyClass {
            CAMetalLayer::class()
        }

        #[unsafe(method(canBecomeFirstResponder))]
        fn can_become_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(layoutSubviews))]
        fn layout_subviews(&self) {
            let _: () = unsafe { msg_send![super(self), layoutSubviews] };
            crate::window::refresh_metrics(self.id());
            crate::insets::safe_area(self.id(), self);
            crate::posture::refresh(self.id(), self);
            callback_done();
        }

        #[unsafe(method(safeAreaInsetsDidChange))]
        fn safe_area_changed(&self) {
            let _: () = unsafe { msg_send![super(self), safeAreaInsetsDidChange] };
            crate::insets::safe_area(self.id(), self);
            crate::posture::refresh(self.id(), self);
            callback_done();
        }

        #[unsafe(method(traitCollectionDidChange:))]
        fn traits_changed(&self, previous: Option<&UITraitCollection>) {
            let _: () = unsafe { msg_send![super(self), traitCollectionDidChange: previous] };
            crate::prefs::changed();
            callback_done();
        }

        #[unsafe(method(touchesBegan:withEvent:))]
        fn touches_began(&self, touches: &NSSet<UITouch>, event: Option<&UIEvent>) {
            touch::began(self, touches, event);
            callback_done();
        }

        #[unsafe(method(touchesMoved:withEvent:))]
        fn touches_moved(&self, touches: &NSSet<UITouch>, _event: Option<&UIEvent>) {
            touch::moved(self, touches);
            callback_done();
        }

        #[unsafe(method(touchesEnded:withEvent:))]
        fn touches_ended(&self, touches: &NSSet<UITouch>, _event: Option<&UIEvent>) {
            touch::ended(self, touches);
            callback_done();
        }

        #[unsafe(method(touchesCancelled:withEvent:))]
        fn touches_cancelled(&self, touches: &NSSet<UITouch>, _event: Option<&UIEvent>) {
            touch::cancelled(self, touches);
            callback_done();
        }

        #[unsafe(method(pressesBegan:withEvent:))]
        fn presses_began(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            let unclaimed = keyboard::began(self.id(), presses, keyboard::Typing::App);
            if !unclaimed.is_empty() {
                let _: () =
                    unsafe { msg_send![super(self), pressesBegan: &*unclaimed, withEvent: event] };
            }
            callback_done();
        }

        #[unsafe(method(pressesEnded:withEvent:))]
        fn presses_ended(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            let unclaimed = keyboard::ended(self.id(), presses);
            if !unclaimed.is_empty() {
                let _: () =
                    unsafe { msg_send![super(self), pressesEnded: &*unclaimed, withEvent: event] };
            }
            callback_done();
        }

        #[unsafe(method(pressesCancelled:withEvent:))]
        fn presses_cancelled(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            let unclaimed = keyboard::ended(self.id(), presses);
            if !unclaimed.is_empty() {
                let _: () = unsafe {
                    msg_send![super(self), pressesCancelled: &*unclaimed, withEvent: event]
                };
            }
            callback_done();
        }

        #[unsafe(method(hovered:))]
        fn hovered(&self, recognizer: &UIHoverGestureRecognizer) {
            pointer::hovered(self, recognizer);
            callback_done();
        }

        #[unsafe(method(scrolled:))]
        fn scrolled(&self, recognizer: &UIPanGestureRecognizer) {
            pointer::scrolled(self, recognizer);
            callback_done();
        }

        #[unsafe(method(wheeled:))]
        fn wheeled(&self, recognizer: &UIPanGestureRecognizer) {
            pointer::wheeled(self, recognizer);
            callback_done();
        }

        #[unsafe(method(coasted:))]
        fn coasted(&self, link: &CADisplayLink) {
            pointer::coasted(self, link);
            callback_done();
        }

        #[unsafe(method(pinched:))]
        fn pinched(&self, recognizer: &UIPinchGestureRecognizer) {
            pointer::pinched(self, recognizer);
            callback_done();
        }

        #[unsafe(method(rotated:))]
        fn rotated(&self, recognizer: &UIRotationGestureRecognizer) {
            pointer::rotated(self, recognizer);
            callback_done();
        }

        #[unsafe(method(isAccessibilityElement))]
        fn is_accessibility_element(&self) -> bool {
            self.access().is_some_and(|access| access.is_element())
        }

        #[unsafe(method_id(accessibilityElements))]
        fn accessibility_elements(&self) -> Option<Retained<NSArray>> {
            self.access().and_then(|access| unsafe {
                Retained::retain(access.elements().cast::<NSArray>())
            })
        }

        #[unsafe(method_id(accessibilityHitTest:withEvent:))]
        fn accessibility_hit_test(
            &self,
            point: CGPoint,
            _event: Option<&UIEvent>,
        ) -> Option<Retained<AnyObject>> {
            self.access().and_then(|access| unsafe {
                Retained::retain(access.hit_test((point.x, point.y)).cast::<AnyObject>())
            })
        }

        #[unsafe(method(accessibilityPerformEscape))]
        fn accessibility_escape(&self) -> bool {
            let dismissible = self.access().is_some_and(|access| access.dismissible());
            if dismissible {
                keyboard::tap(self.id(), NamedKey::Escape);
                callback_done();
            }
            dismissible
        }

        #[unsafe(method(canPerformAction:withSender:))]
        fn can_perform(&self, action: Sel, _sender: Option<&AnyObject>) -> bool {
            self.ivars()
                .edit_menu
                .get()
                .is_some_and(|(_, menu)| offers(menu, action))
        }
    }

    unsafe impl UIResponderStandardEditActions for AquaView {
        #[unsafe(method(copy:))]
        fn copy_selection(&self, _sender: Option<&AnyObject>) {
            self.shortcut('c');
        }

        #[unsafe(method(cut:))]
        fn cut_selection(&self, _sender: Option<&AnyObject>) {
            self.shortcut('x');
        }

        #[unsafe(method(paste:))]
        fn paste_clipboard(&self, _sender: Option<&AnyObject>) {
            self.shortcut('v');
        }

        #[unsafe(method(selectAll:))]
        fn select_all(&self, _sender: Option<&AnyObject>) {
            let Some((at, EditMenu::Field { filled, secret, .. })) = self.ivars().edit_menu.get()
            else {
                return;
            };
            crate::window::select_text(self.id());
            self.show_edit_menu(
                at,
                EditMenu::Field {
                    selected: true,
                    filled,
                    secret,
                },
            );
        }
    }

    unsafe impl UIGestureRecognizerDelegate for AquaView {
        #[unsafe(method(gestureRecognizer:shouldRecognizeSimultaneouslyWithGestureRecognizer:))]
        fn recognizes_together(
            &self,
            _recognizer: &UIGestureRecognizer,
            _other: &UIGestureRecognizer,
        ) -> bool {
            true
        }
    }

    unsafe impl UIDragInteractionDelegate for AquaView {
        #[unsafe(method_id(dragInteraction:itemsForBeginningSession:))]
        fn begin_drag(
            &self,
            _interaction: &UIDragInteraction,
            session: &ProtocolObject<dyn UIDragSession>,
        ) -> Retained<NSArray<UIDragItem>> {
            self.drag_source().begin(self, session)
        }

        #[unsafe(method(dragInteraction:sessionAllowsMoveOperation:))]
        fn allows_moving(
            &self,
            _interaction: &UIDragInteraction,
            _session: &ProtocolObject<dyn UIDragSession>,
        ) -> bool {
            false
        }

        #[unsafe(method_id(dragInteraction:previewForLiftingItem:session:))]
        fn lifting(
            &self,
            _interaction: &UIDragInteraction,
            _item: &UIDragItem,
            session: &ProtocolObject<dyn UIDragSession>,
        ) -> Option<Retained<UITargetedDragPreview>> {
            self.drag_source().preview(self, session)
        }

        #[unsafe(method(dragInteraction:session:didEndWithOperation:))]
        fn drag_ended(
            &self,
            _interaction: &UIDragInteraction,
            session: &ProtocolObject<dyn UIDragSession>,
            operation: UIDropOperation,
        ) {
            self.drag_source().end(session, operation);
        }
    }

    unsafe impl UIDropInteractionDelegate for AquaView {
        #[unsafe(method(dropInteraction:canHandleSession:))]
        fn accepts_drop(
            &self,
            _interaction: &UIDropInteraction,
            session: &ProtocolObject<dyn UIDropSession>,
        ) -> bool {
            drop::accepts(session)
        }

        #[unsafe(method(dropInteraction:sessionDidEnter:))]
        fn drop_entered(
            &self,
            _interaction: &UIDropInteraction,
            session: &ProtocolObject<dyn UIDropSession>,
        ) {
            drop::entered(self, session);
            callback_done();
        }

        #[unsafe(method_id(dropInteraction:sessionDidUpdate:))]
        fn drop_moved(
            &self,
            _interaction: &UIDropInteraction,
            session: &ProtocolObject<dyn UIDropSession>,
        ) -> Retained<UIDropProposal> {
            drop::moved(self, session);
            callback_done();
            UIDropProposal::initWithDropOperation(
                UIDropProposal::alloc(MainThreadMarker::from(self)),
                UIDropOperation::Copy,
            )
        }

        #[unsafe(method(dropInteraction:sessionDidExit:))]
        fn drop_left(
            &self,
            _interaction: &UIDropInteraction,
            _session: &ProtocolObject<dyn UIDropSession>,
        ) {
            drop::left(self);
            callback_done();
        }

        #[unsafe(method(dropInteraction:performDrop:))]
        fn drop_performed(
            &self,
            _interaction: &UIDropInteraction,
            session: &ProtocolObject<dyn UIDropSession>,
        ) {
            drop::dropped(self, session);
            callback_done();
        }
    }

    unsafe impl UIPointerInteractionDelegate for AquaView {
        #[unsafe(method_id(pointerInteraction:styleForRegion:))]
        fn pointer_style(
            &self,
            _interaction: &UIPointerInteraction,
            _region: &UIPointerRegion,
        ) -> Option<Retained<UIPointerStyle>> {
            Some(cursor::style(
                self.ivars().pointer_shape.get(),
                MainThreadMarker::from(self),
            ))
        }
    }

    unsafe impl UIEditMenuInteractionDelegate for AquaView {
        #[unsafe(method(editMenuInteraction:targetRectForConfiguration:))]
        fn menu_target(
            &self,
            _interaction: &UIEditMenuInteraction,
            configuration: &UIEditMenuConfiguration,
        ) -> CGRect {
            let at = configuration.sourcePoint();
            CGRect::new(
                CGPoint::new(at.x, at.y - MENU_CLEARANCE),
                CGSize::new(1.0, MENU_CLEARANCE * 2.0),
            )
        }
    }
);

fn offers(menu: EditMenu, action: Sel) -> bool {
    match menu {
        EditMenu::Reading => action == sel!(copy:),
        EditMenu::Field {
            selected,
            filled,
            secret,
        } => {
            let taking = action == sel!(copy:) || action == sel!(cut:);
            (taking && selected && !secret)
                || (action == sel!(paste:) && crate::clipboard::can_paste())
                || (action == sel!(selectAll:) && filled && !selected)
        }
    }
}

impl AquaView {
    pub(crate) fn new(mtm: MainThreadMarker, id: WindowId, frame: CGRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Ivars {
            window: id,
            contacts: RefCell::default(),
            edit_menu: Cell::new(None),
            menu_interaction: OnceCell::new(),
            pressed_button: Cell::new(PointerButton::Primary),
            coasting: RefCell::new(None),
            pointer_shape: Cell::new(PointerShape::System),
            pointer_interaction: OnceCell::new(),
            drop_interaction: OnceCell::new(),
            drag_source: crate::drag_out::Source::default(),
        });
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }

    pub(crate) fn id(&self) -> WindowId {
        self.ivars().window
    }

    pub(crate) fn drag_source(&self) -> &crate::drag_out::Source {
        &self.ivars().drag_source
    }

    pub(crate) fn contacts(&self) -> &RefCell<Vec<u64>> {
        &self.ivars().contacts
    }

    pub(crate) fn pressed_button(&self) -> &Cell<PointerButton> {
        &self.ivars().pressed_button
    }

    pub(crate) fn coasting(&self) -> &RefCell<Option<pointer::Coasting>> {
        &self.ivars().coasting
    }

    fn shortcut(&self, letter: char) {
        keyboard::shortcut(self.id(), letter);
        callback_done();
    }

    pub(crate) fn show_edit_menu(&self, at: Point, menu: EditMenu) {
        self.ivars().edit_menu.set(Some((at, menu)));
        let interaction = self.ivars().menu_interaction.get_or_init(|| {
            let mtm = MainThreadMarker::from(self);
            let interaction = UIEditMenuInteraction::initWithDelegate(
                UIEditMenuInteraction::alloc(mtm),
                Some(ProtocolObject::from_ref(self)),
            );
            let attached: &ProtocolObject<dyn UIInteraction> =
                ProtocolObject::from_ref(&*interaction);
            self.addInteraction(attached);
            interaction
        });
        let configuration = unsafe {
            UIEditMenuConfiguration::configurationWithIdentifier_sourcePoint(
                None,
                CGPoint::new(f64::from(at.x), f64::from(at.y)),
                MainThreadMarker::from(self),
            )
        };
        interaction.presentEditMenuWithConfiguration(&configuration);
    }

    fn access(&self) -> Option<SharedAccess> {
        crate::state::window(self.id(), |window| window.access.clone()).flatten()
    }

    pub(crate) fn enable_file_drop(&self) {
        self.ivars().drop_interaction.get_or_init(|| {
            let interaction = UIDropInteraction::initWithDelegate(
                UIDropInteraction::alloc(MainThreadMarker::from(self)),
                ProtocolObject::from_ref(self),
            );
            let attached: &ProtocolObject<dyn UIInteraction> =
                ProtocolObject::from_ref(&*interaction);
            self.addInteraction(attached);
            interaction
        });
    }

    pub(crate) fn set_pointer_shape(&self, shape: PointerShape) {
        if self.ivars().pointer_shape.replace(shape) != shape
            && let Some(interaction) = self.ivars().pointer_interaction.get()
        {
            interaction.invalidate();
        }
    }

    pub(crate) fn attach_pointer_input(&self) {
        let mtm = MainThreadMarker::from(self);
        let interaction = self.ivars().pointer_interaction.get_or_init(|| {
            UIPointerInteraction::initWithDelegate(
                UIPointerInteraction::alloc(mtm),
                Some(ProtocolObject::from_ref(self)),
            )
        });
        let attached: &ProtocolObject<dyn UIInteraction> = ProtocolObject::from_ref(&**interaction);
        self.addInteraction(attached);
        let hover = unsafe {
            UIHoverGestureRecognizer::initWithTarget_action(
                UIHoverGestureRecognizer::alloc(mtm),
                Some(self),
                Some(sel!(hovered:)),
            )
        };
        hover.setCancelsTouchesInView(false);
        self.addGestureRecognizer(&hover);
        for (kind, action) in [
            (UIScrollTypeMask::Continuous, sel!(scrolled:)),
            (UIScrollTypeMask::Discrete, sel!(wheeled:)),
        ] {
            let scroll = unsafe {
                UIPanGestureRecognizer::initWithTarget_action(
                    UIPanGestureRecognizer::alloc(mtm),
                    Some(self),
                    Some(action),
                )
            };
            scroll.setAllowedScrollTypesMask(kind);
            self.attach_trackpad_gesture(&scroll);
        }
        let pinch = unsafe {
            UIPinchGestureRecognizer::initWithTarget_action(
                UIPinchGestureRecognizer::alloc(mtm),
                Some(self),
                Some(sel!(pinched:)),
            )
        };
        self.attach_trackpad_gesture(&pinch);
        let rotation = unsafe {
            UIRotationGestureRecognizer::initWithTarget_action(
                UIRotationGestureRecognizer::alloc(mtm),
                Some(self),
                Some(sel!(rotated:)),
            )
        };
        self.attach_trackpad_gesture(&rotation);
    }

    fn attach_trackpad_gesture(&self, recognizer: &UIGestureRecognizer) {
        recognizer.setAllowedTouchTypes(&NSArray::new());
        recognizer.setDelegate(Some(ProtocolObject::from_ref(self)));
        self.addGestureRecognizer(recognizer);
    }
}
