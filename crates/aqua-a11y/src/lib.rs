#![forbid(unsafe_code)]

mod action;
mod bridge;
mod dom;
mod frame;
mod inspector;
mod tree;

pub use accesskit;
pub use bridge::{
    A11yBridge, BridgeActionHandler, BridgeActivationHandler, BridgeDeactivationHandler,
    Connection, WakeFn,
};
pub use dom::{
    dom_action_for_click, dom_inline_child_count, dom_node_id, dom_node_key, dom_tag,
    dom_tag_with_options, parse_dom_node_key, project_dom_node, project_dom_node_with_options,
    DomElementSpec, DomLinkSpec, DomProjectionOptions, DOM_LINK_ATTRIBUTE, DOM_NODE_ATTRIBUTE,
    MANAGED_ATTRIBUTES,
};
pub use frame::Frame;
pub use inspector::{inspect, render_json, render_text, InspectorNode};
pub use tree::{build_tree_update, map_role, pack_node_id, unpack_node_id, A11yTree};
