const words = {
  en: { hint: "Draw a line, box, arrow, curve or table. The stroke is cleaned up when you lift the pen.", undo: "Undo", clear: "Clear", failed: "This stroke was not recognized, so it stays as drawn.", line: "Line", arc: "Curve", arrow: "Arrow", node: "Box", table: "Table" },
  ko: { hint: "선, 상자, 화살표, 곡선, 표를 그려 보세요. 펜을 떼면 획이 다듬어집니다.", undo: "되돌리기", clear: "모두 지우기", failed: "알아보지 못해 그린 그대로 두었습니다.", line: "선", arc: "곡선", arrow: "화살표", node: "상자", table: "표" },
};
const find = (id) => document.getElementById(id);
const paper = find("paper");
const strokes = [];
const waiting = new Map();
let port = null;
let copy = words.en;
let count = 0;
let current = null;

function ask(method, params) {
  if (!port) return Promise.reject(new Error("not connected"));
  count += 1;
  const id = String(count);
  return new Promise((resolve, reject) => {
    waiting.set(id, { resolve, reject });
    port.postMessage({ id, method, params });
  });
}

function show(context) {
  copy = words[context.language] ?? words.en;
  document.documentElement.lang = context.language;
  document.documentElement.dataset.theme = context.theme;
  for (const id of ["hint", "undo", "clear"]) find(id).textContent = copy[id];
}

function draw(name, attributes) {
  const element = document.createElementNS("http://www.w3.org/2000/svg", name);
  for (const [key, value] of Object.entries(attributes)) element.setAttribute(key, value);
  return element;
}

const joined = (points) => points.map((point) => point.join(",")).join(" ");
const box = ([[left, top], [right, bottom]]) =>
  draw("rect", { x: Math.min(left, right), y: Math.min(top, bottom), width: Math.abs(right - left), height: Math.abs(bottom - top) });

function arrow([[fromX, fromY], [toX, toY]]) {
  const angle = Math.atan2(toY - fromY, toX - fromX);
  const wing = (turn) => `${toX - 14 * Math.cos(angle + turn)},${toY - 14 * Math.sin(angle + turn)}`;
  return draw("path", { d: `M${fromX},${fromY}L${toX},${toY}M${wing(0.5)}L${toX},${toY}L${wing(-0.5)}` });
}

function arc([from, middle, to]) {
  const bend = [0, 1].map((axis) => 2 * middle[axis] - (from[axis] + to[axis]) / 2);
  return draw("path", { d: `M${from.join(",")}Q${bend.join(",")} ${to.join(",")}` });
}

function shape(result) {
  const [kind, points] = Object.entries(result)[0] ?? [];
  if (!Array.isArray(points)) return null;
  if (kind === "node" || kind === "table") return { kind, element: box(points) };
  if (kind === "arrow") return { kind, element: arrow(points) };
  if (kind === "arc") return { kind, element: arc(points) };
  if (kind === "line") return { kind, element: draw("polyline", { points: joined(points) }) };
  return null;
}

function refresh() {
  find("undo").disabled = find("clear").disabled = strokes.length === 0;
}

function place(event) {
  const area = paper.getBoundingClientRect();
  return [((event.clientX - area.left) / area.width) * 600, ((event.clientY - area.top) / area.height) * 320].map((value) => Math.round(value * 10) / 10);
}

async function finish(stroke) {
  try {
    const { output } = await ask("action.run", { action: "normalize", input: { points: stroke.points } });
    const clean = shape(output.result);
    if (!clean) throw new Error("unknown shape");
    if (!strokes.includes(stroke)) return;
    stroke.element.replaceWith(clean.element);
    stroke.element = clean.element;
    find("shape").textContent = copy[clean.kind];
  } catch {
    stroke.element.classList.remove("trace");
    find("shape").textContent = copy.failed;
  }
}

paper.addEventListener("pointerdown", (event) => {
  if (current || !port) return;
  paper.setPointerCapture(event.pointerId);
  current = { points: [place(event)], element: draw("polyline", { class: "trace" }) };
  paper.append(current.element);
});
paper.addEventListener("pointermove", (event) => {
  if (!current || current.points.length >= 2000) return;
  current.points.push(place(event));
  current.element.setAttribute("points", joined(current.points));
});
function lift() {
  const stroke = current;
  current = null;
  if (!stroke) return;
  if (stroke.points.length < 2) return stroke.element.remove();
  strokes.push(stroke);
  refresh();
  void finish(stroke);
}
paper.addEventListener("pointerup", lift);
paper.addEventListener("pointercancel", lift);
find("undo").addEventListener("click", () => { strokes.pop().element.remove(); refresh(); });
find("clear").addEventListener("click", () => { strokes.splice(0).forEach((stroke) => stroke.element.remove()); refresh(); });

window.addEventListener("message", (event) => {
  if (port || event.source !== window.parent || event.data?.type !== "lattice.plugin.connect") return;
  port = event.ports[0];
  port.onmessage = ({ data }) => {
    if (data.event === "context") return show(data.data);
    const call = waiting.get(data.id);
    if (!call) return;
    waiting.delete(data.id);
    if (data.ok) call.resolve(data.result);
    else call.reject(new Error(data.error));
  };
  void ask("context.get").then((context) => {
    show(context);
    return ask("ui.resize", { height: Math.ceil(document.body.getBoundingClientRect().height) + 4 });
  });
});
