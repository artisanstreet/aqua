import { Effect, Match } from "effect";
import layout from "../../target/layout.json";

type Bounds = typeof layout.cell;

const load = (row: number, time: number) => {
  const seed = (time + Math.imul(row, 0x9e3779b9)) >>> 0;
  const a = Math.imul(seed ^ (seed >>> 16), 0x7feb352d);
  const b = Math.imul(a ^ (a >>> 15), 0x846ca68b);
  return (b ^ (b >>> 16)) >>> 0;
};

const level = (row: number, column: number, sample: number) => {
  const time = sample + column;
  const group = Math.floor((time + (row % 4)) / 4);
  return (load(row, group) % 5) + (load(row, time) % 4);
};

const formatter = ({ field, row }: (typeof layout.text)[number]) =>
  Match.value(field).pipe(
    Match.when("sample", () => (n: number) => `Sample ${String(n).padStart(4, "0")}`),
    Match.when("latency", () => (n: number) => `${12 + (load(row, n) % 280)} ms`),
    Match.when("requests", () => (n: number) => String(100 + (load(row, n) % 9800))),
    Match.orElse(() => undefined),
  );

const mount = Effect.sync(() => {
  const root = document.body;
  root.style.margin = "0";
  root.style.background = layout.background;
  root.style.fontFamily = layout.font;
  const place = <K extends keyof HTMLElementTagNameMap>(
    tag: K,
    { x, y, width, height }: Bounds,
  ) => {
    const node = document.createElement(tag);
    Object.assign(node.style, {
      position: "absolute",
      left: `${x}px`,
      top: `${y}px`,
      width: `${width}px`,
      height: `${height}px`,
    });
    root.append(node);
    return node;
  };
  const updates: Array<(sample: number) => void> = [];
  for (const block of layout.blocks) {
    place("div", block.bounds).style.background = block.color;
  }
  for (const label of layout.text) {
    const node = place("div", label.bounds);
    node.textContent = label.value;
    node.style.color = label.color;
    node.style.fontSize = `${label.size}px`;
    node.style.lineHeight = `${label.bounds.height}px`;
    const format = formatter(label);
    if (format) {
      updates.push((sample) => {
        node.textContent = format(sample);
      });
    }
  }
  for (let row = 0; row < layout.rows; row++) {
    for (let column = 0; column < layout.columns; column++) {
      const node = place("div", {
        ...layout.cell,
        x: layout.cell.x + column * layout.step_x,
        y: layout.cell.y + row * layout.step_y,
      });
      const paint = (sample: number) => {
        node.style.backgroundColor = layout.scale[level(row, column, sample)];
      };
      paint(0);
      updates.push(paint);
    }
  }
  const advance = place("button", layout.button);
  advance.textContent = layout.advance;
  Object.assign(advance.style, {
    background: layout.accent,
    color: layout.background,
    font: `15px "${layout.font}"`,
    border: 0,
    borderRadius: "7px",
    padding: 0,
  });
  let sample = 0;
  const step = Effect.sync(() => {
    sample++;
    for (const update of updates) update(sample);
  });
  advance.addEventListener("click", () => Effect.runSync(step));
});

Effect.runSync(mount);
