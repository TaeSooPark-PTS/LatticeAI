const words = {
  en: {
    piece: "Music", play: "Play", stop: "Stop", speed: "Speed", before: "Previous page", after: "Next page", heads: "Show the notes that were read",
    hint: "Click a bar to play from there. Compare what you hear and the marked heads with the print. Orange bars need a look.",
    none: "There is no music yet. Run \"Read a page\" with a picture or a PDF of printed music first.",
    loading: "Loading", failed: "This did not work. Choose the music again to retry.",
    page: "Page {page} of {pages}", state: "{bars} bars and {notes} notes read", fine: "All times add up.", look: "Bars to look at: {count}",
    bar: "Bar {number}: {reasons}",
    reasons: {
      short: "too short ({beats} of {expected} quarters)", long: "too long ({beats} instead of {expected} quarters)", uneven: "staves end at different times",
      guessed: "a length was corrected to fit", staves: "fewer staves than elsewhere",
    },
  },
  ko: {
    piece: "곡", play: "재생", stop: "멈춤", speed: "빠르기", before: "앞 장", after: "다음 장", heads: "읽은 음표 표시",
    hint: "마디를 누르면 거기서부터 들려줍니다. 들리는 소리와 표시된 음표를 인쇄된 악보와 견주어 보세요. 주황색 마디는 확인이 필요합니다.",
    none: "아직 곡이 없습니다. 먼저 인쇄된 악보의 그림이나 PDF로 \"악보 한 장 읽기\"를 실행해 주세요.",
    loading: "불러오는 중", failed: "불러오지 못했습니다. 곡을 다시 고르면 한 번 더 시도합니다.",
    page: "{pages}장 가운데 {page}장", state: "마디 {bars}개, 음표 {notes}개를 읽음", fine: "박자가 모두 맞습니다.", look: "확인할 마디 {count}개",
    bar: "{number}마디: {reasons}",
    reasons: {
      short: "박자가 모자람 (4분음표 {expected}개 중 {beats}개)", long: "박자가 넘침 (4분음표 {expected}개 자리에 {beats}개)", uneven: "보표마다 끝나는 때가 다름",
      guessed: "박자에 맞게 길이를 고침", staves: "다른 줄보다 보표가 적음",
    },
  },
};
const { Player, sounding, playedBar, barAt } = MusicPlayer;
const find = (id) => document.getElementById(id);
const canvas = find("page");
const surface = canvas.getContext("2d");
const waiting = new Map();
let port = null;
let copy = words.en;
let count = 0;
let piece = null;
let player = null;
let sound = null;
let shown = null;
let turning = -1;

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
const number = (value) => value.toLocaleString(document.documentElement.lang, { maximumFractionDigits: 2 });
const fit = () => ask("ui.resize", { height: Math.ceil(document.body.getBoundingClientRect().height) + 4 }).catch(() => {});

function speak(context) {
  copy = words[context.language] ?? words.en;
  document.documentElement.lang = context.language;
  document.documentElement.dataset.theme = context.theme;
  for (const id of ["piece", "speed", "heads"]) find(`${id}-name`).textContent = copy[id];
  for (const id of ["before", "after", "hint"]) find(id).textContent = copy[id];
  describe();
}

function reasonsOf({ reasons, beats, expected }) {
  const values = { beats: number(beats), expected: number(expected) };
  return reasons.map((reason) => filled(copy.reasons[reason], values)).join(", ");
}

function describe() {
  find("play").textContent = player?.playing ? copy.stop : copy.play;
  find("speed-now").textContent = find("speed").value;
  if (!piece) return;
  const { bars, notes, doubts, pages } = piece.facts;
  const look = doubts.length === 0 ? copy.fine : filled(copy.look, { count: number(doubts.length) });
  find("state").textContent = `${filled(copy.state, { bars: number(bars), notes: number(notes) })} · ${look}`;
  if (shown) find("page-now").textContent = filled(copy.page, { page: shown.page + 1, pages });
  find("doubts").replaceChildren(...doubts.map((doubt) => {
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = filled(copy.bar, { number: doubt.number, reasons: reasonsOf(doubt) });
    button.addEventListener("click", () => void turnTo(doubt.page).then(() => from(doubt.bar)));
    const line = document.createElement("li");
    line.append(button);
    return line;
  }));
}

function draw() {
  if (!piece || !shown) return;
  const scale = canvas.width / shown.size[0];
  surface.clearRect(0, 0, canvas.width, canvas.height);
  surface.drawImage(shown.picture, 0, 0, canvas.width, canvas.height);
  const paint = (bar, colour) => {
    const { page, place } = piece.music.bars[bar];
    if (page !== shown.page) return;
    const [left, top, right, bottom] = place.map((value) => value * scale);
    surface.fillStyle = colour;
    surface.fillRect(left, top - 8, right - left, bottom - top + 16);
  };
  const ring = (x, y, colour, wide) => {
    surface.strokeStyle = colour;
    surface.lineWidth = wide;
    surface.beginPath();
    surface.arc(x * scale, y * scale, 6, 0, 7);
    surface.stroke();
  };
  for (const { bar } of piece.facts.doubts) paint(bar, "rgba(240, 150, 30, 0.22)");
  if (find("heads").checked) for (const [x, y, , unsure] of shown.heads) ring(x, y, unsure ? "#e0641a" : "#2f9e6a", 1.5);
  const quarter = player.now();
  const now = playedBar(piece.music.played, quarter);
  if (now < 0 || (!player.playing && quarter === 0)) return;
  paint(piece.music.played[now][0], "rgba(74, 125, 255, 0.14)");
  if (!player.playing) return;
  for (const [, , , , bar, x, y] of sounding(piece.music.sounds, quarter)) {
    if (piece.music.bars[bar].page === shown.page) ring(x, y, "#2457e6", 4);
  }
}

function tick() {
  if (!player?.playing) return;
  player.fill();
  const quarter = player.now();
  if (quarter > player.end + 0.5) {
    halt();
    player.from = 0;
  } else {
    const bar = piece.music.played[playedBar(piece.music.played, quarter)][0];
    const { page } = piece.music.bars[bar];
    if (page !== shown.page && turning < 0) void turnTo(page);
    requestAnimationFrame(tick);
  }
  draw();
}

function halt() {
  player?.stop();
  describe();
}

function play(quarter) {
  void sound.resume?.();
  player.start(quarter >= player.end ? 0 : quarter, Number(find("speed").value));
  describe();
  requestAnimationFrame(tick);
}

function from(bar) {
  const own = piece.music.played.find(([index]) => index === bar);
  if (own) play(own[1]);
}

function bytesOf(text) {
  const letters = atob(text);
  return Uint8Array.from(letters, (letter) => letter.charCodeAt(0));
}

async function turnTo(page) {
  if (shown?.page === page) return;
  const here = piece;
  turning = page;
  try {
    const { size, picture, heads } = await run("show", { id: here.id, page });
    const image = await createImageBitmap(new Blob([bytesOf(picture)], { type: "image/png" }));
    if (here !== piece) return;
    shown = { page, size, heads, picture: image };
    canvas.width = 1400;
    canvas.height = Math.round((1400 * size[1]) / size[0]);
    find("before").disabled = page === 0;
    find("after").disabled = page + 1 >= here.facts.pages;
    describe();
    draw();
    await fit();
  } catch {
    if (here === piece) find("state").textContent = copy.failed;
  } finally {
    turning = -1;
  }
}

async function choose(id) {
  halt();
  [piece, shown] = [null, null];
  find("doubts").replaceChildren();
  find("state").textContent = copy.loading;
  find("play").disabled = true;
  try {
    const [facts, music] = await Promise.all([run("open", { id }), run("hear", { id })]);
    if (find("pieces").value !== id) return;
    const last = music.played.at(-1);
    sound ??= new AudioContext();
    player = new Player(sound, music.sounds, last ? last[1] + last[2] : 0);
    piece = { id, facts, music };
    find("play").disabled = music.sounds.length === 0;
    await turnTo(0);
  } catch {
    find("state").textContent = copy.failed;
  }
}

find("pieces").addEventListener("change", (event) => void choose(event.target.value));
find("before").addEventListener("click", () => { halt(); void turnTo(shown.page - 1); });
find("after").addEventListener("click", () => { halt(); void turnTo(shown.page + 1); });
find("heads").addEventListener("change", draw);
find("speed").addEventListener("input", () => {
  if (player?.playing) player.start(player.now(), Number(find("speed").value));
  describe();
});
find("play").addEventListener("click", () => {
  if (player.playing) halt();
  else play(player.now());
  draw();
});
canvas.addEventListener("click", (event) => {
  if (!piece || !shown) return;
  const area = canvas.getBoundingClientRect();
  const scale = shown.size[0] / area.width;
  const bar = barAt(piece.music.bars, shown.page, (event.clientX - area.left) * scale, (event.clientY - area.top) * scale);
  if (bar >= 0) from(bar);
});

async function start() {
  speak(await ask("context.get"));
  const { pieces } = await run("list", {});
  find("pieces").replaceChildren(...pieces.map(({ id, title }) => new Option(title, id)));
  find("pieces").disabled = pieces.length === 0;
  await fit();
  if (pieces.length === 0) find("state").textContent = copy.none;
  else await choose(pieces[0].id);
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
