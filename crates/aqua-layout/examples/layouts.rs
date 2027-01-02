use std::io::Write;

use aqua_core::{Insets, Size};
use aqua_layout::editor::{border_to_taffy, snap_measured_size_to_device_pixels, to_taffy};
use aqua_style::{Align, Axis, Edges, Extent, Justify, LayoutStyle, Length, Offset, Spacing};
use taffy::util::ResolveOrZero as _;
use taffy::{AvailableSpace, NodeId, TaffyTree};

struct Source(u64);

impl Source {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) % limit
    }

    fn pick<T: Copy>(&mut self, values: &[T]) -> T {
        values[self.below(values.len() as u64) as usize]
    }

    fn rarely(&mut self, one_in: u64) -> bool {
        self.below(one_in) == 0
    }
}

#[derive(Clone, Copy, Default)]
struct Words {
    unit: f32,
    count: u32,
    line: f32,
}

impl Words {
    fn size(self, width: Option<f32>) -> Size {
        let fitting = width.map_or(self.count, |width| {
            ((width / self.unit + 0.001).floor() as u32).max(1)
        });
        let lines = self.count.div_ceil(fitting).max(1);
        Size::new(
            self.count.min(fitting) as f32 * self.unit,
            lines as f32 * self.line,
        )
    }
}

struct Node {
    style: LayoutStyle,
    border: f32,
    align: usize,
    own_align: usize,
    justify: usize,
    words: Option<Words>,
    children: Vec<Node>,
}

const ALIGNS: [Align; 5] = [
    Align::Start,
    Align::End,
    Align::Center,
    Align::Stretch,
    Align::Baseline,
];
const JUSTIFIES: [Justify; 6] = [
    Justify::Start,
    Justify::End,
    Justify::Center,
    Justify::SpaceBetween,
    Justify::SpaceAround,
    Justify::SpaceEvenly,
];

fn bound(source: &mut Source, one_in: u64, most: u64) -> Length {
    match (source.below(one_in), source.below(3)) {
        (0, 0) => Length::Pct(source.pick(&[25.0, 50.0, 100.0])),
        (0, _) => Length::Px(source.below(most * 4) as f32 / 4.0),
        _ => Length::Auto,
    }
}

fn padding(source: &mut Source) -> Edges<Spacing> {
    let used = source.rarely(3);
    let mut edge = || match used {
        true => Spacing::Px(source.below(25) as f32 / 2.0),
        false => Spacing::ZERO,
    };
    Edges {
        left: edge(),
        top: edge(),
        right: edge(),
        bottom: edge(),
    }
}

fn offsets(source: &mut Source, auto_in: u64) -> Edges<Offset> {
    let mut edge = || match source.rarely(auto_in) {
        true => Offset::Auto,
        false => Offset::Px(source.below(33) as f32 / 2.0),
    };
    Edges {
        left: edge(),
        top: edge(),
        right: edge(),
        bottom: edge(),
    }
}

fn node(source: &mut Source, depth: u32, wraps: bool) -> Node {
    let leaf = depth == 0 || source.rarely(4);
    let align = source.below(5) as usize;
    let own_align = match source.rarely(5) {
        true => source.below(5) as usize + 1,
        false => 0,
    };
    let justify = source.below(6) as usize;
    let axis = source.pick(&[Axis::Row, Axis::Column]);
    let style = LayoutStyle {
        width: Extent::Length(bound(source, 4, 200)),
        height: Extent::Length(bound(source, 4, 120)),
        min_width: bound(source, 9, 80),
        min_height: bound(source, 9, 60),
        max_width: bound(source, 9, 240),
        max_height: bound(source, 9, 200),
        flex_grow: source.pick(&[0.0, 0.0, 0.0, 1.0, 2.0, 0.5]),
        flex_shrink: source.pick(&[1.0, 1.0, 0.0, 2.0]),
        axis,
        wrap: wraps && axis == Axis::Row && source.rarely(3),
        align: ALIGNS[align].into(),
        align_self: own_align
            .checked_sub(1)
            .map(|index| taffy::style::AlignItems::from(ALIGNS[index])),
        justify: JUSTIFIES[justify].into(),
        flex_basis: bound(source, 9, 90),
        gap: Spacing::Px(source.pick(&[0.0, 0.0, 4.0, 6.5])),
        padding: padding(source),
        margin: match source.rarely(5) {
            true => offsets(source, 5),
            false => Edges::<Offset>::ZERO,
        },
        absolute: source.rarely(14).then(|| offsets(source, 2)),
        ..LayoutStyle::default()
    };
    let border = source.pick(&[0.0, 0.0, 0.0, 0.0, 1.0]);
    let words = (leaf && !source.rarely(4)).then(|| Words {
        unit: source.below(40) as f32 + 5.0,
        count: source.below(12) as u32 + 1,
        line: source.below(12) as f32 + 12.0,
    });
    let count = match leaf {
        true => 0,
        false => source.below(4) + 1,
    };
    Node {
        style,
        border,
        align,
        own_align,
        justify,
        words,
        children: (0..count).map(|_| node(source, depth - 1, wraps)).collect(),
    }
}

fn mounted(tree: &mut TaffyTree<Words>, node: &Node, scale: f32) -> NodeId {
    let mut style = to_taffy(&node.style, scale);
    style.border = border_to_taffy(Insets::uniform(node.border), scale);
    let children: Vec<NodeId> = node
        .children
        .iter()
        .map(|child| mounted(tree, child, scale))
        .collect();
    match node.words {
        Some(words) => tree.new_leaf_with_context(style, words),
        None => tree.new_with_children(style, &children),
    }
    .expect("invariant: taffy takes every style here")
}

struct Sink(Vec<u8>);

impl Sink {
    fn word(&mut self, value: u32) {
        self.0.extend(value.to_le_bytes());
    }

    fn real(&mut self, value: f32) {
        self.word(value.to_bits());
    }

    fn length(&mut self, value: Length) {
        let (kind, value) = match value {
            Length::Px(value) => (0, value),
            Length::Pct(value) => (1, value / 100.0),
            Length::Auto => (2, 0.0),
        };
        self.word(kind);
        self.real(value);
    }

    fn offsets(&mut self, value: Edges<Offset>) {
        for edge in [value.left, value.top, value.right, value.bottom] {
            self.length(match edge {
                Offset::Px(value) => Length::Px(value),
                Offset::Pct(value) => Length::Pct(value),
                Offset::Auto => Length::Auto,
            });
        }
    }

    fn node(&mut self, tree: &TaffyTree<Words>, node: &Node, id: NodeId) {
        let style = &node.style;
        self.word((style.axis == Axis::Column).into());
        self.word(style.wrap.into());
        for length in [
            style.width.length().unwrap_or(Length::Auto),
            style.height.length().unwrap_or(Length::Auto),
            style.min_width,
            style.min_height,
            style.max_width,
            style.max_height,
            style.flex_basis,
        ] {
            self.length(length);
        }
        self.real(style.flex_grow);
        self.real(style.flex_shrink);
        self.word(node.align as u32);
        self.word(node.own_align as u32);
        self.word(node.justify as u32);
        let padding = style.padding;
        for space in [
            style.gap,
            padding.left,
            padding.top,
            padding.right,
            padding.bottom,
        ] {
            self.length(match space {
                Spacing::Px(value) => Length::Px(value),
                Spacing::Pct(value) => Length::Pct(value),
            });
        }
        self.real(node.border);
        self.offsets(style.margin);
        self.word(style.absolute.is_some().into());
        self.offsets(style.absolute.unwrap_or(Edges::<Offset>::AUTO));
        let words = node.words.unwrap_or_default();
        self.real(words.unit);
        self.word(words.count);
        self.real(words.line);
        let layout = tree
            .layout(id)
            .expect("invariant: every node here was laid out");
        for value in [
            layout.location.x,
            layout.location.y,
            layout.size.width,
            layout.size.height,
        ] {
            self.real(value);
        }
        self.word(node.children.len() as u32);
        let children = tree
            .children(id)
            .expect("invariant: every node here is in the tree");
        for (child, id) in node.children.iter().zip(children) {
            self.node(tree, child, id);
        }
    }
}

fn measured(
    known: taffy::geometry::Size<Option<f32>>,
    available: AvailableSpace,
    words: Words,
    scale: f32,
) -> taffy::geometry::Size<f32> {
    let limit = match available {
        AvailableSpace::Definite(width) => Some(width / scale),
        AvailableSpace::MinContent => Some(0.0),
        AvailableSpace::MaxContent => None,
    };
    let device = snap_measured_size_to_device_pixels(words.size(limit), scale);
    taffy::geometry::Size {
        width: known.width.unwrap_or(device.w),
        height: known.height.unwrap_or(device.h),
    }
}

fn main() -> std::io::Result<()> {
    let path = std::env::args()
        .nth(1)
        .expect("name the file for the layouts");
    let mut sink = Sink(Vec::new());
    for seed in 1..=4000_u64 {
        let mut source = Source(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let scale = source.pick(&[1.0, 1.25, 1.5, 2.0]);
        let (width, height) = (
            source.below(600) as f32 + 40.0,
            source.below(500) as f32 + 40.0,
        );
        let depth = source.below(4) as u32 + 1;
        let mut root = node(&mut source, depth, seed % 4 == 0);
        root.words = None;
        root.border = 0.0;
        root.style = LayoutStyle {
            width: Extent::Length(Length::Px(width / scale)),
            height: Extent::Length(Length::Px(height / scale)),
            axis: root.style.axis,
            wrap: root.style.wrap,
            align: root.style.align,
            justify: root.style.justify,
            gap: root.style.gap,
            padding: root.style.padding,
            ..LayoutStyle::default()
        };
        let mut tree = TaffyTree::new();
        tree.disable_rounding();
        let id = mounted(&mut tree, &root, scale);
        let space = taffy::geometry::Size {
            width: AvailableSpace::Definite(width),
            height: AvailableSpace::Definite(height),
        };
        tree.compute_layout_with_measure(id, space, |input, _, words, style| {
            let words = words.copied();
            let mut output = taffy::compute_leaf_layout(
                input,
                style,
                |_, _| 0.0,
                |known, available| match words {
                    Some(words) => measured(known, available.width, words, scale),
                    None => known.map(|size| size.unwrap_or(0.0)),
                },
            );
            if let Some(words) = words {
                output.baselines = taffy::tree::Baselines::from_first(Some(
                    words.line * 0.75 * scale
                        + style.padding.top.resolve_or_zero(None, |_, _| 0.0)
                        + style.border.top.resolve_or_zero(None, |_, _| 0.0),
                ));
            }
            output
        })
        .expect("invariant: taffy lays out every tree here");
        sink.real(scale);
        sink.real(width);
        sink.real(height);
        sink.node(&tree, &root, id);
    }
    std::fs::File::create(path)?.write_all(&sink.0)
}
