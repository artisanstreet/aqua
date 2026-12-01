# Authoring UI

`App::run` mounts the root once. A component receives its scope, declares its dependencies and returns an element. Child builders convert directly into elements.

```rust
use aqua::state::Scope;
use aqua::ui::{Button, Container, Element, Text};

fn counter(scope: &Scope) -> Element {
    let (count, set_count) = scope.signal(0u64);
    let label = scope.derive(|deps| {
        let count = deps.track(count);
        move || count.get().to_string()
    });
    Container::column()
        .child(Text::new(label))
        .child(Button::new("Add").on_activate(move || set_count.update(|n| *n += 1)))
        .into()
}
```

`element.bind(aqua::property::TextColor, color)` binds a typed property.
Targets include `Text`, `Appearance`, `Layout`, `Opacity`, `TextColor`,
`Background`, `Label` and `Scroll`. Bindings retain their source identity and version;
they use the graph's boundary scheduler and enqueue typed property writes.
An accessible label update does not invalidate paint or layout.

`When::new(condition, yes, no)` owns a structural region. Each branch
factory receives its owner scope and runs on entry. Leaving the branch
disposes its signals, resources and bindings. Equal condition writes preserve
the mounted branch.

`Collection<K, T>` owns stable records and an indexed order. `insert`,
`update`, `update_field`, `remove` and `move_before` retain their meaning as
deltas. `count_where` and `query` maintain aggregates and sorted membership
from those deltas. `Query::configure` explicitly scans the data when filter
or sort rules change and returns the inspected record count.

`LiveList::new(collection, row)` and `LiveList::query(query, row)` virtualize
by default. A row factory receives its owner scope, stable key and observable
record. Only resident rows allocate record signals and bindings; eviction
disposes them. Record updates do not reconstruct collection snapshots or
rerun row factories. Structural updates currently rebuild the engine's key
snapshot and height index while retaining surviving row nodes and scopes.
Use `.mount_all()` when every row must be mounted.

`element.layout_boundary(Size::new(width, height))` declares fixed external
dimensions, including fixed minimum and maximum sizes and no flex growth or
shrink. Internal layout updates compute that subtree against its committed
size. Content-sized containers retain ordinary ancestor and sibling
propagation. Changing the boundary's own layout, viewport, scale or fonts can
require wider layout work.

Enable `runtime.tree().update_log().set_enabled(true)` to collect bounded
property and work traces. `drain()` returns source versions and target
properties; `drain_work()` returns invalidation, layout, shaping and scene
operations with causal sources. Tracing is disabled by default.

Run `cargo run -p aqua --example conversation -- --headless` for the
headless lifecycle, or omit `--headless` on Windows for the native window.
The `conversation` example combines 20,000 records, an unread aggregate,
query filtering, virtual rows and targeted token appends. `Context::view (legacy)`
remains as a deprecated compatibility path for subtree reconstruction.

## Factory inventory

| Factory | Builder input |
|---|---|
| `Container::new()` | container |
| `Text::new(content)` | literal or `ReadSignal` (`content: impl TextSource`) |
| `Button::builder()` | activation |
| `Scroll::new()` | scrollable viewport |
| `Canvas::new()` | custom painter |
| `Viewport3D::new()` | programmable GPU viewport |
| `Checkbox::new(label)` | stateless toggle, app-owned `checked` |
| `Slider::new(value)` | 0..=1 visual value |
| `Dropdown::new(label)` | activator + open notification |
| `Tabs::new()` | tab row, app-owned `selected` |
| `Fragment::new()` | structural group, no node |
| `Dynamic::new(source)` | explicit `ReadSignal` text |
| `Media::new(image)` | visual asset layer |
| `When::new(condition, yes, no)` | owned conditional region |
| `LiveList::new(collection, row)` | persistent virtualized record list |
| `Aqua::List::<T>()` | snapshot row list |
| `Aqua::Table::<T>()` | virtualized-capable table |
| `Aqua::Column::<T>(id)` | column builder → `Column<T>` |
| `App::new()` | root application builder |
| `Config::default()` | authoring config builder |
| `Window::new()` | authoring window builder |
| `Style::new()` | empty partial style |

Capitalized names are intentional (`#[allow(non_snake_case)]` on the
impl).

## Children: arrays, `Vec`s, lazy iterators

`.children()` accepts arrays, vectors, or iterators and appends in call
order. It can be mixed with `.child()` without changing sibling order:

```rust
use aqua::Aqua;

let ui = Container::new()
    .children([header(), composer()])
    .children(extra_components) // Vec<Element>
    .children(todos.iter().map(todo_row))
    .build();
```

These expressions run when the builder runs. Use `When` for changing branches
and `LiveList` for changing collections. Passing an iterator alone does not
create a reactive subscription.

## Collections: `List`, `Table`, `Column`, `fr`

```rust
use aqua::{Aqua, fr, px};

// 100k rows, opt-in virtualization (OFF by default), real styles.
let list = List::new()
    .items(rows.iter().cloned())       // arrays, Vecs, lazy iterators
    .key(|r: &Row| r.id)              // K: Into<Key>
    .row(|r: &Row| Text::new(r.name.clone()).build())
    .styles([LIST_STYLE])
    .virtualize()                     // opt in; default mounts every row
    .build();

// Table with a shared width plan and real header elements.
let table = Table::new()
    .items(rows.iter().cloned())
    .key(|r: &Row| r.id)
    .columns([
        ColumnBuilder::new("name")
            .header(|| Text::new("Name").build())
            .cell(|r: &Row| Text::new(r.name.clone()).build())
            .width(fr(2.0))
            .build(),
        ColumnBuilder::new("value")
            .header(|| Text::new("Value").build())
            .cell(|r: &Row| Text::new(format!("{}", r.value)).build())
            .width(px(90.0))
            .min_width(60)
            .build(),
    ])
    .styles([TABLE_STYLE]) // bound the virtualized viewport here
    .header_styles([HEADER_STYLE])
    .row_styles([ROW_STYLE])
    .cell_styles([CELL_STYLE])
    .virtualize()
    .build();
```

Rules (frozen contract [`COLLECTION_IMPLEMENTATION_CONTRACT.md`](COLLECTION_IMPLEMENTATION_CONTRACT.md)):

- `fr` is a table-track helper returning `ColumnWidth`. It does not extend
  `Length`: padding, margins, radii, and window sizes stay px-only.
- Table headers are arbitrary real elements. Sorting/ordering is
  application-owned: put a real `Button` in the header that re-sorts your
  signal — never a fake control.
- Column widths use explicit `px`, `pct`, or proportional `fr` tracks.
  There is no implicit scan of virtual rows to fit content.
- Runtime construction implies no reactive subscription. Structural updates
  go through explicit `Context::view (legacy)` dependencies; targeted prop updates
  flow through bindings.

## Compatibility: explicit reconstructing views

```rust
fn app(cx: &aqua::Context) -> impl aqua::IntoView {
    let (rows_r, rows_w) = cx.scope().signal(Vec::<Row>::new());
    cx.view((rows_r,), move |(rows,)| render(&rows))
}
```

The dependency tuple is the whole subscription set. See
[`APPLICATION.md`](APPLICATION.md) and [`REACTIVITY.md`](REACTIVITY.md).

## Layout delegation

`UiApp::layout` delegates to `View::compute_layout(&mut UiTree, Size,
&dyn TextMeasurer)` when a view is mounted and falls back to direct tree
layout otherwise. App code never calls either directly: drive frames through
`sync()` + `build_scene_into(..)`.
