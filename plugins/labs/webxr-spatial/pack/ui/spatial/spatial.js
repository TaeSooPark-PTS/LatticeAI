"use strict";

const WORDS = {
  en: {
    title: "Graph", find: "Find", none: "Choose…", enter: "Enter in the headset", around: "Place in my room", leave: "Leave",
    trial: "Compare space and plane", stop: "Stop the comparison",
    ready: (count) => `${count} items. Drag to turn, pinch or scroll to come closer, tap to see what is connected.`,
    others: (count) => `${count} more here`,
    ask: (at, of) => `${at}/${of}: tap the one that is connected with both orange dots.`,
    done: "Thank you. The answers are on their way to the computer.",
    errors: {
      code: "Open the address that your computer shows, or scan its code.",
      away: "The computer cannot be reached, or it ended this address.",
      draw: "This device cannot draw in space (WebGL 2 is missing).",
      session: "The headset did not start.",
    },
  },
  ko: {
    title: "그래프", find: "찾기", none: "고르기…", enter: "헤드셋으로 들어가기", around: "내 방에 놓기", leave: "나가기",
    trial: "공간과 평면 비교하기", stop: "비교 그만하기",
    ready: (count) => `항목 ${count}개. 끌어서 돌리고, 두 손가락이나 휠로 다가가고, 눌러서 이어진 항목을 보세요.`,
    others: (count) => `함께 보는 기기 ${count}대`,
    ask: (at, of) => `${at}/${of}: 주황색 점 두 개와 모두 이어진 항목을 누르세요.`,
    done: "고마워요. 답을 컴퓨터로 보냈어요.",
    errors: {
      code: "컴퓨터에 나온 주소를 열거나 코드를 찍어 주세요.",
      away: "컴퓨터에 닿지 않거나, 이 주소가 끝났어요.",
      draw: "이 기기는 공간을 그릴 수 없어요. (WebGL 2가 없어요)",
      session: "헤드셋이 시작되지 않았어요.",
    },
  },
};
const language = navigator.language.startsWith("ko") ? "ko" : "en";
const words = WORDS[language];
const at = (id) => document.getElementById(id);
const COLORS = [[0.61, 0.76, 0.94], [0.55, 0.86, 0.72], [0.95, 0.78, 0.5], [0.86, 0.66, 0.93], [0.93, 0.6, 0.62], [0.75, 0.8, 0.45]];
const ASKED = [1, 0.55, 0.1];
const PLACE = [0, 1.35, -1.3];
const POINTER_MS = 80;
const GONE_MS = 4000;

const state = {
  scene: null, near: [], chosen: null, flat: false, trial: null, model: placed(...PLACE, 0.75),
  yaw: 0.4, pitch: 0.3, far: 3, pan: [0, 0], session: null, others: new Map(), own: null,
};
let painter = null;
let wanted = false;

const position = (index) => state.scene.points[index][state.flat ? "flat" : "deep"];

function redraw() {
  if (wanted || state.session) return;
  wanted = true;
  requestAnimationFrame(() => {
    wanted = false;
    screen();
  });
}

function dress() {
  const { scene, near, chosen, trial, others } = state;
  const asked = trial ? scene.questions[trial.at].from : [];
  const lit = new Set(chosen === null ? [] : [chosen, ...near[chosen]]);
  const kinds = [...new Set(scene.points.map((point) => point.kind))];
  const dots = scene.points.flatMap((point, index) => {
    const color = asked.includes(index) ? ASKED : COLORS[kinds.indexOf(point.kind) % COLORS.length];
    const size = 0.028 + 0.008 * Math.min(6, Math.sqrt(near[index].size)) + (index === chosen || asked.includes(index) ? 0.025 : 0);
    return [...position(index), size, ...color, lit.size && !lit.has(index) && !trial ? 0.35 : 1];
  });
  const lines = scene.lines.flatMap(([one, other]) => {
    const bright = !trial && (one === chosen || other === chosen) ? 0.95 : 0.4;
    return [one, other].flatMap((end) => [...position(end), 0.6, 0.7, 0.82, bright]);
  });
  const now = performance.now();
  for (const [name, other] of others) {
    if (now - other.seen > GONE_MS) others.delete(name);
    else if (other.at) {
      dots.push(...other.at, 0.05, ...other.color, 1);
      if (other.from) lines.push(...other.from, ...other.color, 0.7, ...other.at, ...other.color, 0.7);
    }
  }
  const texts = [];
  const named = trial ? [] : [...lit].slice(0, 24);
  for (const index of named) texts.push({ text: scene.points[index].title, at: position(index), lift: 0.09, tall: index === chosen ? 0.05 : 0.035 });
  if (state.session) texts.push({ text: at("state").textContent, at: [0, 1.25, 0], lift: 0, tall: 0.06 });
  painter.fill(painter.dotShape, dots);
  painter.fill(painter.lineShape, lines);
  painter.write(texts);
}

function camera() {
  const canvas = at("stage");
  const projection = perspective(0.9, canvas.width / Math.max(1, canvas.height), 0.05, 50);
  const turn = state.flat ? turned(0, 0) : turned(state.yaw, state.pitch);
  const wide = Math.max(1, canvas.height / Math.max(1, canvas.width));
  return { view: multiply(placed(state.pan[0], state.pan[1], -state.far * wide), turn), projection };
}

function screen() {
  const canvas = at("stage");
  const sharp = Math.min(2, window.devicePixelRatio);
  [canvas.width, canvas.height] = [canvas.clientWidth * sharp, canvas.clientHeight * sharp];
  const { gl } = painter;
  dress();
  gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  gl.viewport(0, 0, canvas.width, canvas.height);
  gl.clearColor(0.051, 0.075, 0.106, 1);
  gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
  const { view, projection } = camera();
  painter.eye(view, projection, canvas.height);
}

function under(x, y) {
  const canvas = at("stage");
  const { view, projection } = camera();
  const [wide, tall] = [canvas.clientWidth, canvas.clientHeight];
  let best = null;
  state.scene.points.forEach((_, index) => {
    const [px, py, , w] = apply(multiply(projection, view), position(index));
    if (w <= 0) return;
    const far = Math.hypot((px / w + 1) / 2 * wide - x, (1 - py / w) / 2 * tall - y);
    if (far < 28 && (!best || far - w * 0.5 < best.rank)) best = { index, rank: far - w * 0.5 };
  });
  if (best) return { index: best.index, spot: position(best.index) };
  const deep = -view[14];
  const seen = [(x / wide * 2 - 1) * deep / projection[0] - view[12], (1 - y / tall * 2) * deep / projection[5] - view[13], 0];
  const spot = [0, 1, 2].map((axis) => view[axis * 4] * seen[0] + view[axis * 4 + 1] * seen[1]);
  return { index: null, spot };
}

function along(origin, direction) {
  let best = null;
  state.scene.points.forEach((_, index) => {
    const spot = apply(state.model, position(index)).slice(0, 3);
    const gap = spot.map((part, axis) => part - origin[axis]);
    const deep = gap.reduce((sum, part, axis) => sum + part * direction[axis], 0);
    if (deep < 0.05) return;
    const off = Math.hypot(...gap.map((part, axis) => part - deep * direction[axis])) / deep;
    if (off < 0.05 && (!best || off < best.off)) best = { index, off };
  });
  return best?.index ?? null;
}

function choose(index) {
  if (state.trial) return index === null ? undefined : reply(index);
  state.chosen = index;
  at("find").value = index === null ? "" : String(index);
  at("chosen").textContent = index === null ? "" : `${state.scene.points[index].title} · ${state.near[index].size}`;
  point(index === null ? null : position(index));
  redraw();
}

function say(text) {
  at("state").textContent = text;
}

function greet() {
  const count = state.others.size;
  say(words.ready(state.scene.points.length) + (count ? ` ${words.others(count)}` : ""));
}

function ask() {
  const { questions } = state.scene;
  const question = questions[state.trial.at];
  state.flat = !question.deep;
  Object.assign(state, { yaw: 0.4, pitch: 0.3, far: 3, pan: [0, 0] });
  say(words.ask(state.trial.at + 1, questions.length));
  state.trial.since = performance.now();
  redraw();
}

function finish() {
  state.trial = null;
  state.flat = false;
  at("trial").textContent = words.trial;
  greet();
  redraw();
}

async function reply(index) {
  const { trial, scene } = state;
  const { from } = scene.questions[trial.at];
  if (from.includes(index)) return;
  trial.answers.push({ question: trial.at, chosen: index, seconds: (performance.now() - trial.since) / 1000 });
  trial.at += 1;
  if (trial.at < scene.questions.length) return ask();
  const id = [...crypto.getRandomValues(new Uint8Array(16))].map((byte) => byte.toString(16).padStart(2, "0")).join("");
  const sealed = await state.keys.answers.close({ id, headset: Boolean(state.session), answers: trial.answers });
  finish();
  const sent = await fetch(`/box/${state.box}`, { method: "POST", body: sealed }).catch(() => null);
  say(sent?.ok ? words.done : words.errors.away);
}

let told = 0;
let line = null;

async function point(spot, from = null) {
  const now = performance.now();
  if (line?.readyState !== WebSocket.OPEN || state.trial || now - told < POINTER_MS) return;
  told = now;
  state.own.count += 1;
  line.send(await state.keys.pointer.close({ who: state.own.who, count: state.own.count, at: spot, from }));
}

function connect() {
  line = new WebSocket(`wss://${location.host}/room/${state.box}`);
  line.binaryType = "arraybuffer";
  line.onmessage = async ({ data }) => {
    const heard = await state.keys.pointer.open(new Uint8Array(data)).catch(() => null);
    const spots = [heard?.at, heard?.from].filter((spot) => spot !== null && spot !== undefined);
    if (!heard || !Number.isSafeInteger(heard.who) || spots.some((spot) => spot.length !== 3 || !spot.every(Number.isFinite))) return;
    const known = state.others.get(heard.who);
    if (known && heard.count <= known.count) return;
    const color = COLORS[heard.who % COLORS.length];
    state.others.set(heard.who, { count: heard.count, at: heard.at, from: heard.from, color, seen: performance.now() });
    if (!known && !state.trial) greet();
    redraw();
  };
  line.onclose = () => setTimeout(connect, 3000);
}

function hands() {
  const canvas = at("stage");
  const down = new Map();
  let moved = 0;
  canvas.onpointerdown = (event) => {
    canvas.setPointerCapture(event.pointerId);
    down.set(event.pointerId, event);
    if (down.size === 1) moved = 0;
  };
  canvas.onpointermove = (event) => {
    const before = down.get(event.pointerId);
    if (!before) return void point(under(event.offsetX, event.offsetY).spot);
    const [dx, dy] = [event.offsetX - before.offsetX, event.offsetY - before.offsetY];
    moved += Math.hypot(dx, dy);
    const others = [...down.values()].filter((one) => one.pointerId !== event.pointerId);
    if (others.length) {
      const far = (one) => Math.hypot(one.offsetX - others[0].offsetX, one.offsetY - others[0].offsetY);
      state.far = Math.min(8, Math.max(0.4, state.far * far(before) / Math.max(1, far(event))));
    } else if (state.flat) {
      const step = state.far * 0.97 / canvas.clientHeight;
      state.pan = [state.pan[0] + dx * step, state.pan[1] - dy * step];
    } else {
      state.yaw += dx * 0.006;
      state.pitch = Math.min(1.5, Math.max(-1.5, state.pitch + dy * 0.006));
    }
    down.set(event.pointerId, event);
    redraw();
  };
  canvas.onpointerup = (event) => {
    if (down.size === 1 && moved < 8) choose(under(event.offsetX, event.offsetY).index);
    down.delete(event.pointerId);
  };
  canvas.onpointercancel = (event) => down.delete(event.pointerId);
  canvas.onwheel = (event) => {
    event.preventDefault();
    state.far = Math.min(8, Math.max(0.4, state.far * Math.exp(event.deltaY * 0.001)));
    redraw();
  };
  canvas.onkeydown = ({ key }) => {
    const turn = { ArrowLeft: [-0.1, 0], ArrowRight: [0.1, 0], ArrowUp: [0, -0.1], ArrowDown: [0, 0.1] }[key];
    if (turn) [state.yaw, state.pitch] = [state.yaw + turn[0], state.pitch + turn[1]];
    if (key === "+" || key === "-") state.far *= key === "+" ? 0.9 : 1.1;
    redraw();
  };
  window.onresize = redraw;
}

const rayOf = (pose) => {
  const { matrix, position: from } = pose.transform;
  return { origin: [from.x, from.y, from.z], direction: [-matrix[8], -matrix[9], -matrix[10]] };
};
const intoScene = (spot) => spot.map((part, axis) => (part - state.model[12 + axis]) / state.model[0]);

async function enter(mode) {
  if (state.session) return state.session.end();
  const { gl } = painter;
  const session = await navigator.xr.requestSession(mode, { optionalFeatures: ["local-floor", "hand-tracking"] });
  await gl.makeXRCompatible();
  const layer = new XRWebGLLayer(session, gl);
  await session.updateRenderState({ baseLayer: layer });
  const floor = await session.requestReferenceSpace("local-floor").catch(() => null);
  const space = floor ?? (await session.requestReferenceSpace("local"));
  state.model = placed(PLACE[0], floor ? PLACE[1] : 0, PLACE[2], 0.75);
  state.session = session;
  at("enter").textContent = words.leave;
  const held = new Map();
  session.onselect = ({ frame, inputSource }) => {
    const pose = frame.getPose(inputSource.targetRaySpace, space);
    if (pose) choose(along(rayOf(pose).origin, rayOf(pose).direction));
  };
  session.onsqueezestart = ({ inputSource }) => held.set(inputSource, null);
  session.onsqueezeend = ({ inputSource }) => held.delete(inputSource);
  session.onend = () => {
    state.session = null;
    at("enter").textContent = at("enter").dataset.name;
    redraw();
  };
  const draw = (_, frame) => {
    session.requestAnimationFrame(draw);
    const seen = frame.getViewerPose(space);
    for (const source of session.inputSources) {
      const pose = frame.getPose(source.targetRaySpace, space);
      if (!pose) continue;
      const { origin, direction } = rayOf(pose);
      const before = held.get(source);
      if (before) for (const axis of [0, 1, 2]) state.model[12 + axis] += (origin[axis] - before[axis]) * 2;
      if (held.has(source)) held.set(source, origin);
      const index = along(origin, direction);
      const end = index === null ? intoScene(origin.map((part, axis) => part + direction[axis] * 1.3)) : position(index);
      point(end, intoScene(origin));
      state.others.set("own", { count: 0, at: end, from: intoScene(origin), color: [1, 1, 1], seen: performance.now() });
    }
    if (!seen) return;
    dress();
    gl.bindFramebuffer(gl.FRAMEBUFFER, layer.framebuffer);
    gl.clearColor(0, 0, 0, mode === "immersive-ar" ? 0 : 1);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
    for (const view of seen.views) {
      const port = layer.getViewport(view);
      gl.viewport(port.x, port.y, port.width, port.height);
      painter.eye(multiply(view.transform.inverse.matrix, state.model), view.projectionMatrix, port.height);
    }
  };
  session.requestAnimationFrame(draw);
}

async function offer() {
  for (const [mode, name] of [["immersive-vr", words.enter], ["immersive-ar", words.around]]) {
    if (await navigator.xr?.isSessionSupported(mode).catch(() => false)) {
      const button = at("enter");
      button.hidden = false;
      button.dataset.name = name;
      button.textContent = name;
      button.onclick = () => enter(mode).catch(() => say(words.errors.session));
      return;
    }
  }
}

async function start() {
  document.documentElement.lang = language;
  document.title = words.title;
  for (const element of document.querySelectorAll("[data-text]")) element.textContent = words[element.dataset.text];
  const parts = new URLSearchParams(location.hash.slice(1));
  state.box = parts.get("box") ?? "";
  if (!/^[0-9a-f]{64}$/.test(state.box) || !parts.get("secret")) return say(words.errors.code);
  const gl = at("stage").getContext("webgl2", { antialias: true, alpha: true });
  if (!gl) return say(words.errors.draw);
  painter = new Painter(gl);
  const secret = plain(parts.get("secret"));
  const uses = ["scene", "answers", "pointer"];
  const keys = await Promise.all(uses.map((use) => keyFor(secret, `lattice spatial ${use}`)));
  state.keys = Object.fromEntries(uses.map((use, index) => [use, keys[index]]));
  state.own = { who: crypto.getRandomValues(new Uint32Array(1))[0], count: 0 };
  const answer = await fetch(`/box/${state.box}`).catch(() => null);
  if (!answer?.ok) return say(words.errors.away);
  state.scene = await state.keys.scene.open(new Uint8Array(await answer.arrayBuffer()));
  state.near = state.scene.points.map(() => new Set());
  for (const [one, other] of state.scene.lines) {
    state.near[one].add(other);
    state.near[other].add(one);
  }
  const names = state.scene.points.map(({ title }, index) => new Option(title, String(index)));
  at("find").replaceChildren(new Option(words.none, ""), ...names.toSorted((one, other) => one.text.localeCompare(other.text, language)));
  at("find").onchange = () => choose(at("find").value === "" ? null : Number(at("find").value));
  at("trial").hidden = !state.scene.questions.length;
  at("trial").onclick = () => {
    if (state.trial) return finish();
    choose(null);
    state.trial = { at: 0, answers: [] };
    at("trial").textContent = words.stop;
    ask();
  };
  hands();
  connect();
  await offer();
  greet();
  redraw();
}

start();
