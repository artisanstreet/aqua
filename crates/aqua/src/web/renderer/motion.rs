use std::collections::{hash_map::Entry, HashMap, HashSet};

use aqua_core::Oklch;
use aqua_graph::{plan_paint_with, FramePlan};
use aqua_motion::Cycle;
use aqua_protocol::{GpuBackend, GpuError};
use aqua_transport::{LayerKey, LayerMotion, MotionLayer};
use wasm_bindgen::{prelude::wasm_bindgen, JsCast, JsValue};
use web_sys::js_sys::{Array, Object};
use web_sys::{Animation, HtmlCanvasElement, HtmlElement};

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(extends = HtmlCanvasElement, js_name = HTMLCanvasElement)]
    type AnimatedCanvas;

    #[wasm_bindgen(method, catch, js_name = animate)]
    fn start(
        this: &AnimatedCanvas,
        frames: &Object,
        options: &Object,
    ) -> Result<Animation, JsValue>;
}

pub(super) trait Painter: GpuBackend<Error = GpuError> {
    fn epoch(&self) -> u64;
    fn paint(&mut self, canvas: &HtmlCanvasElement, plan: &FramePlan) -> Result<(), GpuError>;
}

pub(super) fn compositor<P: Painter>(
    root: HtmlElement,
) -> impl FnMut(&mut P, Vec<MotionLayer>) -> Result<(), GpuError> {
    let mut entries = HashMap::<LayerKey, Tile>::new();
    move |device, layers| {
        let live: HashSet<_> = layers.iter().map(|layer| layer.key).collect();
        entries.retain(|key, _| live.contains(key));
        for layer in layers {
            match entries.entry(layer.key) {
                Entry::Vacant(slot) => {
                    slot.insert(Tile::create(&root, device, layer)?);
                }
                Entry::Occupied(mut slot) => slot.get_mut().update(device, layer)?,
            }
        }
        Ok(())
    }
}

struct Tile {
    frame: HtmlElement,
    canvas: HtmlCanvasElement,
    animation: Animation,
    layer: MotionLayer,
    epoch: u64,
}

impl Drop for Tile {
    fn drop(&mut self) {
        self.animation.cancel();
        self.frame.remove();
    }
}

impl Tile {
    fn create(
        root: &HtmlElement,
        device: &mut impl Painter,
        layer: MotionLayer,
    ) -> Result<Self, GpuError> {
        let document = root
            .owner_document()
            .expect("invariant: browser layers belong to a document");
        let frame: HtmlElement = document
            .create_element("div")
            .map_err(failed)?
            .unchecked_into();
        let canvas: HtmlCanvasElement = document
            .create_element("canvas")
            .map_err(failed)?
            .unchecked_into();
        frame.append_child(&canvas).map_err(failed)?;
        place(&frame, &canvas, &layer).map_err(failed)?;
        paint(device, &canvas, &layer)?;
        let animation = animate(&canvas, layer.motion).map_err(failed)?;
        let tile = Self {
            frame,
            canvas,
            animation,
            layer,
            epoch: device.epoch(),
        };
        root.append_child(&tile.frame).map_err(failed)?;
        Ok(tile)
    }

    fn update(&mut self, device: &mut impl Painter, next: MotionLayer) -> Result<(), GpuError> {
        let resized = self.layer.extent != next.extent;
        let epoch = device.epoch();
        if resized || self.epoch != epoch || self.layer.commands != next.commands {
            paint(device, &self.canvas, &next)?;
            self.epoch = epoch;
        }
        if resized || self.layer.origin != next.origin || self.layer.clip != next.clip {
            place(&self.frame, &self.canvas, &next).map_err(failed)?;
        }
        if self.layer.motion != next.motion {
            self.animation.cancel();
            self.animation = animate(&self.canvas, next.motion).map_err(failed)?;
        }
        self.layer = next;
        Ok(())
    }
}

fn failed(error: JsValue) -> GpuError {
    GpuError::DeviceFailure(format!("compose an animated browser layer: {error:?}"))
}

fn paint(
    device: &mut impl Painter,
    canvas: &HtmlCanvasElement,
    layer: &MotionLayer,
) -> Result<(), GpuError> {
    let plan = plan_paint_with(
        layer.extent,
        Oklch::TRANSPARENT,
        &layer.commands,
        device.capabilities().plan_limits(),
    )
    .map_err(GpuError::PlanRejected)?;
    canvas.set_width(layer.extent.width);
    canvas.set_height(layer.extent.height);
    device.paint(canvas, &plan)
}

fn place(
    frame: &HtmlElement,
    canvas: &HtmlCanvasElement,
    layer: &MotionLayer,
) -> Result<(), JsValue> {
    let [x, y] = layer.origin.map(i64::from);
    let w = i64::from(layer.extent.width);
    let h = i64::from(layer.extent.height);
    let [left, top, right, bottom] = layer
        .clip
        .map_or([x, y, x + w, y + h], |c| c.map(i64::from));
    let (left, top) = (left.max(x), top.max(y));
    let (width, height) = ((x + w).min(right) - left, (y + h).min(bottom) - top);
    frame.set_attribute(
        "style",
        &format!("position:absolute;left:{left}px;top:{top}px;width:{}px;height:{}px;overflow:hidden;pointer-events:none", width.max(0), height.max(0)),
    )?;
    let style = canvas.style();
    style.set_property("position", "absolute")?;
    style.set_property("left", &format!("{}px", x - left))?;
    style.set_property("top", &format!("{}px", y - top))?;
    style.set_property("width", &format!("{w}px"))?;
    style.set_property("height", &format!("{h}px"))?;
    style.set_property("pointer-events", "none")
}

fn animate(canvas: &HtmlCanvasElement, motion: LayerMotion) -> Result<Animation, JsValue> {
    let (property, values, duration) = match motion {
        LayerMotion::Breathing(pulse) => {
            let cycle = Cycle::Pulse {
                period: 1.0,
                floor: pulse.floor,
            };
            let samples: Array = (0..=32)
                .map(|i| JsValue::from(cycle.value(f64::from(i) / 32.0)))
                .collect();
            ("opacity", samples, pulse.period_ms)
        }
        LayerMotion::Turning {
            period_ms,
            center: [x, y],
        } => {
            canvas
                .style()
                .set_property("transform-origin", &format!("{x}px {y}px"))?;
            let turn = Array::of2(&"rotate(0turn)".into(), &"rotate(1turn)".into());
            ("transform", turn, period_ms)
        }
    };
    let frames = Object::from_entries(&Array::of1(&Array::of2(&property.into(), &values)))?;
    let options = Object::from_entries(&Array::of2(
        &Array::of2(&"duration".into(), &duration.into()),
        &Array::of2(&"iterations".into(), &f64::INFINITY.into()),
    ))?;
    canvas
        .unchecked_ref::<AnimatedCanvas>()
        .start(&frames, &options)
}
