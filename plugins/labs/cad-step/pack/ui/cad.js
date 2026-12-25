const words = {
  en: {
    model: "Model", sizes: "Sizes", features: "Features", save: "Save changes",
    looks: { slanted: "Slanted", front: "Front", right: "Right", top: "Top" },
    hint: "Drag to turn, hold Shift and drag to move, scroll to come closer. Arrow keys, + and - work too.",
    none: "There is no model yet. Run \"Save a design\" or \"Add a STEP file\" first.",
    loading: "Building", failed: "This did not work. Choose the model again to retry.", refused: "These changes do not fit, so the last shape stays: {problem}", saved: "Saved.",
    unsaved: "Not saved yet.", partly: "Only part of the edges is drawn, because there are too many.",
    size: "Edges reach {size} {unit}", volume: "Volume {volume} {unit}³",
    body: "{name}: {faces} faces, {edges} edges, {corners} corners", through: "{count} holes through it", hollows: "{count} hollows inside",
    sound: "Every body closes: each edge has a face on both sides.",
    unsound: "Not closed: {loose_edges} loose edges, {turned_edges} edges with turned faces, {open_outlines} open outlines, {corners_beside} corners beside their surface.",
    copies: "{count} parts put together", places: "Put together",
    idle: "Without effect: {names}", left: "Left out of the file: {names}", more: "and {count} more bodies",
    kinds: { colours: "colours", placements: "placements", measures: "measures", meshes: "meshes", wires: "wires" },
  },
  ko: {
    model: "모델", sizes: "치수", features: "피처", save: "변경 저장",
    looks: { slanted: "비스듬히", front: "정면", right: "오른쪽", top: "위" },
    hint: "끌면 돌고, Shift를 누른 채 끌면 옮겨지고, 스크롤하면 가까워집니다. 화살표 키와 +, - 키도 됩니다.",
    none: "아직 모델이 없습니다. 먼저 \"설계 저장\"이나 \"STEP 파일 추가\"를 실행해 주세요.",
    loading: "만드는 중", failed: "되지 않았습니다. 모델을 다시 고르면 한 번 더 시도합니다.", refused: "이 변경으로는 만들 수 없어 마지막 형상을 그대로 둡니다: {problem}", saved: "저장했습니다.",
    unsaved: "아직 저장하지 않았습니다.", partly: "모서리가 너무 많아 일부만 그렸습니다.",
    size: "모서리 기준 크기 {size} {unit}", volume: "부피 {volume} {unit}³",
    body: "{name}: 면 {faces}개, 모서리 {edges}개, 꼭짓점 {corners}개", through: "관통 구멍 {count}개", hollows: "안쪽 빈 공간 {count}개",
    sound: "모든 몸체가 닫혀 있습니다. 모서리마다 양쪽에 면이 있습니다.",
    unsound: "닫히지 않았습니다: 한쪽이 빈 모서리 {loose_edges}개, 면 방향이 어긋난 모서리 {turned_edges}개, 끊긴 윤곽 {open_outlines}개, 면에서 벗어난 꼭짓점 {corners_beside}개",
    copies: "부품 {count}개를 배치했습니다.", places: "배치",
    idle: "효과가 없는 피처: {names}", left: "파일에서 제외한 것: {names}", more: "그 밖에 몸체 {count}개",
    kinds: { colours: "색", placements: "배치", measures: "치수", meshes: "메시", wires: "와이어" },
  },
};
const find = (id) => document.getElementById(id);
const canvas = find("page");
const surface = canvas.getContext("2d");
const waiting = new Map();
let port = null;
let copy = words.en;
let count = 0;
let shown = null;
let eye = { yaw: CadView.looks.slanted[0], pitch: CadView.looks.slanted[1], scale: 1, shift: [0, 0] };
let planned = false;
let turn = 0;
const unchanged = () => ({ sizes: {}, off: [], rounds: [] });
let changes = unchanged();
let note = "";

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
const number = (value) => value.toLocaleString(document.documentElement.lang, { maximumSignificantDigits: 8 });
const say = (text) => { find("state").textContent = text; };
const fail = () => say(copy.failed);

function element(kind, text, ...inside) {
  const own = document.createElement(kind);
  if (text) own.textContent = text;
  own.append(...inside);
  return own;
}

function speak(context) {
  copy = words[context.language] ?? words.en;
  document.documentElement.lang = context.language;
  document.documentElement.dataset.theme = context.theme;
  find("model-name").textContent = copy.model;
  find("sizes-title").textContent = copy.sizes;
  find("features-title").textContent = copy.features;
  find("places-title").textContent = copy.places;
  find("save").textContent = copy.save;
  find("hint").textContent = copy.hint;
  find("views").replaceChildren(...Object.keys(CadView.looks).map((name) => {
    const button = element("button", copy.looks[name]);
    button.type = "button";
    button.disabled = !shown;
    button.addEventListener("click", () => look(name));
    return button;
  }));
  if (shown) describe();
  plan();
}

function plan() {
  if (planned || !shown) return;
  planned = true;
  requestAnimationFrame(paint);
}

function paint() {
  planned = false;
  if (!shown) return;
  const ink = getComputedStyle(document.body).color;
  CadView.draw(surface, CadView.project(shown.lines, eye, shown.middle), { width: canvas.width, height: canvas.height, scale: eye.scale, shift: eye.shift, ink });
}

function fit() {
  let [wide, high] = [1e-9, 1e-9];
  for (const line of CadView.project(shown.lines, eye, shown.middle).flat) {
    for (let at = 0; at < line.length; at += 3) {
      wide = Math.max(wide, Math.abs(line[at]));
      high = Math.max(high, Math.abs(line[at + 1]));
    }
  }
  eye.scale = Math.min(canvas.width / wide, canvas.height / high) * 0.46;
  eye.shift = [0, 0];
}

function look(name) {
  [eye.yaw, eye.pitch] = CadView.looks[name];
  fit();
  plan();
}

function describe() {
  const { facts, whole } = shown.answer;
  const size = facts.highest.map((value, axis) => number(value - facts.lowest[axis])).join(" × ");
  const lines = [filled(copy.size, { size, unit: facts.unit })];
  if (facts.volumes.length > 0) {
    const volume = number(facts.volumes.reduce((sum, own) => sum + own, 0));
    lines.push(filled(copy.volume, { volume, unit: facts.unit }));
  }
  for (const body of facts.bodies.slice(0, 20)) {
    const parts = [filled(copy.body, { ...body, name: body.name || shown.answer.name })];
    if (body.through) parts.push(filled(copy.through, { count: body.through }));
    if (body.hollows) parts.push(filled(copy.hollows, { count: body.hollows }));
    lines.push(parts.join(", "));
  }
  if (facts.copies > 1) lines.push(filled(copy.copies, { count: facts.copies }));
  if (facts.count > 20) lines.push(filled(copy.more, { count: facts.count - 20 }));
  lines.push(facts.sound ? copy.sound : filled(copy.unsound, facts.checks));
  if (facts.idle.length > 0) lines.push(filled(copy.idle, { names: facts.idle.map(({ feature }) => feature).join(", ") }));
  const left = Object.entries(facts.left_out).map(([kind, many]) => `${copy.kinds[kind] ?? kind} ${many}`);
  if (left.length > 0) lines.push(filled(copy.left, { names: left.join(", ") }));
  if (!whole) lines.push(copy.partly);
  find("facts").replaceChildren(...lines.map((line) => element("li", line)));
}

const changed = () => Object.keys(changes.sizes).length + changes.off.length + changes.rounds.length > 0;

function showTree(tree) {
  find("tree").hidden = !tree;
  if (!tree) return;
  find("sizes").replaceChildren(...tree.parameters.map(({ name, formula, value }) => {
    const field = element("input");
    field.value = formula ?? String(value);
    field.addEventListener("change", () => {
      const size = CadView.readSize(field.value);
      if (size === null) { field.value = formula ?? String(value); delete changes.sizes[name]; }
      else changes.sizes[name] = size;
      void redraw();
    });
    const label = element("label", "", element("span", name), field);
    if (formula !== null) {
      const result = element("span", `= ${number(value)}`);
      result.className = "formula";
      label.append(result);
    }
    return label;
  }));
  const many = tree.parts.length > 1;
  const line = (list, part, index, own, sign, title) => {
    const box = element("input");
    box.type = "checkbox";
    box.checked = !own.off;
    box.addEventListener("change", () => {
      changes[list] = changes[list].filter((other) => other[0] !== part || other[1] !== index);
      changes[list].push([part, index, !box.checked]);
      void redraw();
    });
    return element("label", "", box, element("span", `${sign} ${title}${own.name}`));
  };
  find("features").replaceChildren(...tree.parts.flatMap(({ name, features, minus, rounds }, part) => {
    const title = many ? `${name}: ` : "";
    return [
      ...features.map((own, index) => line("off", part, index, own, own.work === "cut" ? "−" : "+", title)),
      ...minus.map((other) => element("p", `− ${title}${other}`)),
      ...rounds.map((own, index) => line("rounds", part, index, own, own.kind === "bevel" ? "◺" : "◜", title)),
    ];
  }));
  find("places-title").hidden = tree.places.length === 0;
  find("places").replaceChildren(...tree.places.map((name) => element("li", name)));
}

async function redraw(first = false) {
  turn += 1;
  const own = turn;
  const id = find("models").value;
  say(copy.loading);
  find("save").disabled = true;
  try {
    const answer = await run("draw", changed() ? { id, changes } : { id });
    if (own !== turn) return;
    if (answer.problem) return say(filled(copy.refused, answer));
    const lines = CadView.readLines(answer.places, answer.counts);
    const middle = answer.facts.highest.map((value, axis) => (value - answer.facts.lowest[axis]) / 2);
    shown = { answer, lines, middle };
    for (const button of find("views").children) button.disabled = false;
    showTree(answer.tree);
    describe();
    if (first) look("slanted");
    plan();
    find("save").disabled = !changed();
    say(changed() ? copy.unsaved : note);
    note = "";
  } catch {
    if (own === turn) fail();
  }
}

function choose() {
  changes = unchanged();
  shown = null;
  surface.clearRect(0, 0, canvas.width, canvas.height);
  find("facts").replaceChildren();
  find("tree").hidden = true;
  return redraw(true);
}

find("models").addEventListener("change", () => void choose());
find("save").addEventListener("click", async () => {
  if (!changed()) return;
  find("save").disabled = true;
  try {
    await run("change", { id: find("models").value, changes });
    changes = unchanged();
    note = copy.saved;
    await redraw();
  } catch {
    find("save").disabled = false;
    fail();
  }
});

function rotate(across, down) {
  eye.yaw -= across;
  eye.pitch = Math.min(Math.PI / 2, Math.max(-Math.PI / 2, eye.pitch + down));
}

let drag = null;
canvas.addEventListener("pointerdown", (event) => {
  if (!shown) return;
  canvas.setPointerCapture(event.pointerId);
  drag = { x: event.clientX, y: event.clientY, slide: event.shiftKey || event.button !== 0 };
});
canvas.addEventListener("pointermove", (event) => {
  if (!drag || !shown) return;
  const [across, down] = [event.clientX - drag.x, event.clientY - drag.y];
  const size = canvas.width / canvas.getBoundingClientRect().width;
  if (drag.slide) eye.shift = [eye.shift[0] + across * size, eye.shift[1] + down * size];
  else rotate(across * 0.008, down * 0.008);
  drag.x = event.clientX;
  drag.y = event.clientY;
  plan();
});
for (const end of ["pointerup", "pointercancel"]) canvas.addEventListener(end, () => { drag = null; });
canvas.addEventListener("contextmenu", (event) => event.preventDefault());
canvas.addEventListener("wheel", (event) => {
  if (!shown) return;
  event.preventDefault();
  eye.scale *= Math.exp(Math.max(-1, Math.min(1, -event.deltaY / 400)));
  plan();
}, { passive: false });
const keys = {
  ArrowLeft: () => rotate(-0.1, 0), ArrowRight: () => rotate(0.1, 0), ArrowUp: () => rotate(0, -0.1), ArrowDown: () => rotate(0, 0.1),
  "+": () => { eye.scale *= 1.25; }, "=": () => { eye.scale *= 1.25; }, "-": () => { eye.scale *= 0.8; },
};
canvas.addEventListener("keydown", (event) => {
  if (!shown || !keys[event.key]) return;
  event.preventDefault();
  keys[event.key]();
  plan();
});

async function start() {
  speak(await ask("context.get"));
  const { models } = await run("list", {});
  find("models").replaceChildren(...models.map(({ id, name }) => new Option(name, id)));
  find("models").disabled = models.length === 0;
  if (models.length === 0) say(copy.none);
  else await choose();
  await ask("ui.resize", { height: Math.ceil(document.body.getBoundingClientRect().height) + 4 });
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
  start().catch(fail);
});
