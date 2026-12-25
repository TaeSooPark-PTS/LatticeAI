const words = {
  en: {
    cloud: "Cloud", mode: "Colours", home: "Whole cloud", above: "From above",
    hint: "Drag to turn, hold Shift and drag to move, scroll to come closer. Click two points to measure. Arrow keys, + and - work too.",
    none: "There is no point cloud yet. Run \"Add a point cloud\" with a LAS or PLY file first.",
    loading: "Loading tiles", failed: "This did not work. Choose the cloud again to retry.",
    state: "{shown} of {kept} points shown", thinned: "thinned from {points}", rounded: "places rounded to {step}",
    place: "Point: {place}", distance: "Distance: {distance} (height {height})",
    modes: { colour: "Own colours", height: "Height", intensity: "Intensity", class: "Class" },
  },
  ko: {
    cloud: "점군", mode: "색", home: "전체 보기", above: "위에서 보기",
    hint: "끌면 돌고, Shift를 누른 채 끌면 옮겨지고, 스크롤하면 가까워집니다. 두 점을 누르면 거리를 잽니다. 화살표 키와 +, - 키도 됩니다.",
    none: "아직 점군이 없습니다. 먼저 LAS나 PLY 파일로 \"점군 추가\"를 실행해 주세요.",
    loading: "타일을 불러오는 중", failed: "불러오지 못했습니다. 점군을 다시 고르면 한 번 더 시도합니다.",
    state: "{kept}개 점 가운데 {shown}개 표시", thinned: "원래 {points}개에서 솎아 냄", rounded: "위치를 {step} 단위로 반올림",
    place: "점: {place}", distance: "거리: {distance} (높이 차 {height})",
    modes: { colour: "원래 색", height: "높이", intensity: "반사 세기", class: "분류" },
  },
};
const STILL = 1_500_000;
const MOVING = 350_000;
const HELD = 3_000_000;
const ASKING = 3;
const find = (id) => document.getElementById(id);
const canvas = find("page");
const surface = canvas.getContext("2d");
const sheet = CloudView.paper(canvas.width, canvas.height);
const picture = new ImageData(new Uint8ClampedArray(sheet.colour.buffer), canvas.width, canvas.height);
const waiting = new Map();
let port = null;
let copy = words.en;
let count = 0;
let cloud = null;
let eye = null;
let busy = 0;
let planned = false;
let settle = 0;
let marks = [];
let missed = false;

function ask(method, params) {
  if (!port) return Promise.reject(new Error("not connected"));
  count += 1;
  const id = String(count);
  return new Promise((resolve, reject) => {
    waiting.set(id, { resolve, reject });
    port.postMessage({ id, method, params });
  });
}

const run = (action, input) => ask("action.run", { action, input }).then(({ output }) => output);
const filled = (text, values) => text.replace(/\{(\w+)\}/g, (_, name) => values[name]);
const number = (value, digits = 0) => value.toLocaleString(document.documentElement.lang, { maximumFractionDigits: digits });

function speak(context) {
  copy = words[context.language] ?? words.en;
  document.documentElement.lang = context.language;
  document.documentElement.dataset.theme = context.theme;
  find("cloud-name").textContent = copy.cloud;
  find("mode-name").textContent = copy.mode;
  for (const id of ["home", "above", "hint"]) find(id).textContent = copy[id];
  for (const option of find("modes").options) option.textContent = copy.modes[option.value];
  plan();
}

function wholeCloud(pitch) {
  const { lowest, highest } = cloud.facts;
  const size = highest.map((value, axis) => value - lowest[axis]);
  eye = { target: size.map((value) => value / 2), distance: Math.max(Math.hypot(...size) * 0.95, 1e-6), yaw: 0.6, pitch };
}

function plan() {
  if (planned || !cloud) return;
  planned = true;
  requestAnimationFrame(show);
}

function moved() {
  clearTimeout(settle);
  settle = setTimeout(() => { settle = 0; plan(); }, 180);
  plan();
}

function describe(points) {
  const { facts } = cloud;
  const parts = [filled(copy.state, { shown: number(points), kept: number(facts.kept) })];
  if (facts.points > facts.kept) parts.push(filled(copy.thinned, { points: number(facts.points) }));
  if (!facts.exact) parts.push(filled(copy.rounded, { step: number(facts.frame.step, 6) }));
  if (busy > 0) parts.push(copy.loading);
  find("state").textContent = missed ? copy.failed : parts.join(" · ");
}

function show() {
  planned = false;
  if (!cloud) return;
  const view = CloudView.camera(eye, canvas.width, canvas.height);
  const { chosen, spacing } = CloudView.choose(cloud.nodes, view, settle ? MOVING : STILL);
  const wanted = new Set(chosen);
  const ready = [];
  let points = 0;
  for (const index of chosen) {
    const tile = cloud.tiles.get(index);
    if (!tile) continue;
    CloudView.tint(tile, find("modes").value, cloud.facts);
    ready.push({ tile, apart: spacing.get(index) });
    points += tile.count;
  }
  const dark = document.documentElement.dataset.theme === "dark";
  CloudView.draw(sheet, ready, view, CloudView.packed(dark ? [20, 26, 40] : [246, 248, 252]));
  surface.putImageData(picture, 0, 0);
  cloud.view = view;
  drawMarks(view);
  describe(points);
  load(chosen, wanted);
}

function load(chosen, wanted) {
  const here = cloud;
  const missing = chosen.filter((index) => !here.tiles.held.has(index) && !here.asked.has(index));
  while (busy < ASKING && missing.length > 0 && !missed) {
    const tiles = missing.splice(0, 48);
    tiles.forEach((index) => here.asked.add(index));
    busy += 1;
    run("tiles", { id: here.id, tiles })
      .then((answer) => {
        for (const { tile, points } of answer.tiles) here.tiles.put(tile, CloudView.decode(points, here.nodes[tile]), wanted);
      })
      .catch(() => { missed = here === cloud; })
      .finally(() => {
        tiles.forEach((index) => here.asked.delete(index));
        busy -= 1;
        plan();
      });
  }
}

const inWorld = (place) => place.map((value, axis) => value + cloud.facts.frame.origin[axis]);

function drawMarks(view) {
  surface.lineWidth = 2;
  surface.strokeStyle = "#ff3d81";
  surface.beginPath();
  marks.forEach((mark, index) => {
    const away = mark.map((value, axis) => value - view.eye[axis]);
    const along = (axis) => away[0] * axis[0] + away[1] * axis[1] + away[2] * axis[2];
    const depth = along(view.forward);
    if (depth <= 0) return;
    const x = canvas.width / 2 + (along(view.right) * view.focal) / depth;
    const y = canvas.height / 2 - (along(view.up) * view.focal) / depth;
    if (index > 0) surface.lineTo(x, y);
    surface.moveTo(x + 5, y);
    surface.arc(x, y, 5, 0, 7);
    surface.moveTo(x, y);
  });
  surface.stroke();
}

function mark(event) {
  const area = canvas.getBoundingClientRect();
  const left = Math.round(((event.clientX - area.left) / area.width) * canvas.width);
  const top = Math.round(((event.clientY - area.top) / area.height) * canvas.height);
  const place = CloudView.pick(sheet, cloud.view, left, top);
  if (!place) return;
  marks = marks.length === 1 ? [marks[0], place] : [place];
  const lines = marks.map((one) => filled(copy.place, { place: inWorld(one).map((value) => number(value, 3)).join(", ") }));
  if (marks.length === 2) {
    const apart = marks[1].map((value, axis) => value - marks[0][axis]);
    lines.push(filled(copy.distance, { distance: number(Math.hypot(...apart), 3), height: number(Math.abs(apart[2]), 3) }));
  }
  find("places").textContent = lines.join(" · ");
  plan();
}

function turn(across, down) {
  eye.yaw += across;
  eye.pitch = Math.min(1.57, Math.max(-1.57, eye.pitch + down));
}

function shift(across, down) {
  const { right, up, focal } = CloudView.camera(eye, canvas.width, canvas.height);
  const scale = eye.distance / focal;
  eye.target = eye.target.map((value, axis) => value - right[axis] * across * scale + up[axis] * down * scale);
}

function closer(times) {
  const { lowest, highest, frame } = cloud.facts;
  const widest = Math.max(...highest.map((value, axis) => value - lowest[axis]), frame.step);
  eye.distance = Math.min(widest * 10, Math.max(widest / 20000, eye.distance * times));
}

let drag = null;
canvas.addEventListener("pointerdown", (event) => {
  if (!cloud) return;
  canvas.setPointerCapture(event.pointerId);
  drag = { x: event.clientX, y: event.clientY, far: 0, slide: event.shiftKey || event.button !== 0 };
});
canvas.addEventListener("pointermove", (event) => {
  if (!drag || !cloud) return;
  const [across, down] = [event.clientX - drag.x, event.clientY - drag.y];
  drag.far += Math.abs(across) + Math.abs(down);
  drag.x = event.clientX;
  drag.y = event.clientY;
  if (drag.slide) shift(across, down);
  else turn(across * 0.006, down * 0.006);
  moved();
});
canvas.addEventListener("pointerup", (event) => {
  const done = drag;
  drag = null;
  if (done && cloud && done.far < 4 && !done.slide) mark(event);
});
canvas.addEventListener("pointercancel", () => { drag = null; });
canvas.addEventListener("contextmenu", (event) => event.preventDefault());
canvas.addEventListener("wheel", (event) => {
  if (!cloud) return;
  event.preventDefault();
  closer(Math.exp(Math.max(-1, Math.min(1, event.deltaY / 400))));
  moved();
}, { passive: false });
const keys = {
  ArrowLeft: () => turn(-0.1, 0), ArrowRight: () => turn(0.1, 0), ArrowUp: () => turn(0, 0.1), ArrowDown: () => turn(0, -0.1),
  "+": () => closer(0.8), "=": () => closer(0.8), "-": () => closer(1.25),
};
canvas.addEventListener("keydown", (event) => {
  if (!cloud || !keys[event.key]) return;
  event.preventDefault();
  keys[event.key]();
  moved();
});
find("home").addEventListener("click", () => { wholeCloud(0.6); moved(); });
find("above").addEventListener("click", () => { wholeCloud(1.57); eye.yaw = 0; moved(); });
find("modes").addEventListener("change", plan);

function offerModes({ paint }) {
  const own = { colour: ["colour"], intensity: ["intensity"], plain: [] }[paint];
  find("modes").replaceChildren(...[...own, "height", "class"].map((mode) => new Option(copy.modes[mode], mode)));
}

async function choose(id) {
  cloud = null;
  marks = [];
  missed = false;
  find("places").textContent = "";
  find("state").textContent = copy.loading;
  try {
    const { facts, tree } = await run("open", { id });
    if (find("clouds").value !== id) return;
    const nodes = CloudView.readTree(tree, facts.frame.step);
    cloud = { id, facts, nodes, tiles: new CloudView.Tiles(HELD), asked: new Set(), view: null };
    offerModes(facts);
    wholeCloud(0.6);
    for (const name of ["modes", "home", "above"]) find(name).disabled = false;
    plan();
  } catch {
    find("state").textContent = copy.failed;
  }
}
find("clouds").addEventListener("change", (event) => void choose(event.target.value));

async function start() {
  speak(await ask("context.get"));
  const { clouds } = await run("list", {});
  find("clouds").replaceChildren(...clouds.map(({ id, name }) => new Option(name, id)));
  find("clouds").disabled = clouds.length === 0;
  await ask("ui.resize", { height: Math.ceil(document.body.getBoundingClientRect().height) + 4 });
  if (clouds.length === 0) find("state").textContent = copy.none;
  else await choose(clouds[0].id);
}

window.addEventListener("message", (event) => {
  if (port || event.source !== window.parent || event.data?.type !== "lattice.plugin.connect") return;
  port = event.ports[0];
  port.onmessage = ({ data }) => {
    if (data.event === "context") return speak(data.data);
    const call = waiting.get(data.id);
    if (!call) return;
    waiting.delete(data.id);
    if (data.ok) call.resolve(data.result);
    else call.reject(new Error(data.error));
  };
  start().catch(() => { find("state").textContent = copy.failed; });
});
