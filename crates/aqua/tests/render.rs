#[path = "render/animation.rs"]
mod animation;
#[path = "render/color.rs"]
mod color;
#[path = "render/cull.rs"]
mod cull;
#[path = "render/detach.rs"]
mod detach;
#[path = "render/host.rs"]
mod host;
#[path = "render/idle.rs"]
mod idle;
#[path = "render/lift.rs"]
mod lift;
#[path = "render/lowering.rs"]
mod lowering;
#[path = "render/mesh.rs"]
mod mesh;
#[path = "render/page.rs"]
mod page;
#[path = "render/persist.rs"]
mod persist;
#[path = "render/shader.rs"]
mod shader;
#[path = "render/shape.rs"]
mod shape;
#[path = "render/span.rs"]
mod span;
mod support;
#[path = "render/text.rs"]
mod text;
#[cfg(windows)]
#[path = "render/lower/dpi.rs"]
mod text_dpi;
#[path = "render/vector.rs"]
mod vector;

#[path = "render/shape-motion.rs"]
mod shape_motion;

#[path = "render/damage.rs"]
mod damage;
