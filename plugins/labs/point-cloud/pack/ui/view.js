const CloudView = (() => {
  const BITS = 21;
  const GREY = [96, 104, 120];
  const CLASSES = {
    1: [170, 170, 170], 2: [161, 121, 74], 3: [138, 188, 96], 4: [84, 158, 64], 5: [38, 120, 50], 6: [206, 84, 62],
    7: [232, 74, 160], 8: [240, 214, 96], 9: [66, 134, 214], 10: [140, 90, 70], 11: [104, 104, 112], 13: [232, 200, 60],
    14: [250, 170, 40], 15: [90, 90, 160], 16: [220, 140, 220], 17: [60, 190, 190], 18: [255, 40, 40],
  };
  const RAMP = [[48, 60, 140], [38, 130, 160], [70, 180, 120], [190, 210, 80], [250, 170, 60], [200, 50, 40]];

  function bytesOf(text) {
    const letters = atob(text);
    const bytes = new Uint8Array(letters.length);
    for (let index = 0; index < letters.length; index += 1) bytes[index] = letters.charCodeAt(index);
    return bytes;
  }

  function readTree(text, step) {
    const bytes = bytesOf(text);
    const nodes = [];
    const open = [{ level: 0, corner: [0, 0, 0], parent: -1 }];
    for (let at = 0; at < bytes.length; at += 3) {
      const { level, corner, parent } = open.pop();
      const width = 2 ** (BITS - level);
      const index = nodes.length;
      const size = width * step;
      const start = corner.map((value) => value * step);
      nodes.push({
        level, width: size, start, middle: start.map((value) => value + size / 2),
        radius: (size * Math.sqrt(3)) / 2, count: bytes[at + 1] + bytes[at + 2] * 256, children: [], parent,
      });
      if (parent >= 0) nodes[parent].children.push(index);
      for (let child = 7; child >= 0; child -= 1) {
        if (!((bytes[at] >> child) & 1)) continue;
        open.push({ level: level + 1, parent: index, corner: corner.map((value, axis) => value + ((child >> axis) & 1) * (width / 2)) });
      }
    }
    return nodes;
  }

  function camera({ target, distance, yaw, pitch }, width, height) {
    const [cosYaw, sinYaw, cosPitch, sinPitch] = [Math.cos(yaw), Math.sin(yaw), Math.cos(pitch), Math.sin(pitch)];
    const forward = [cosPitch * sinYaw, cosPitch * cosYaw, -sinPitch];
    const right = [cosYaw, -sinYaw, 0];
    const up = [sinPitch * sinYaw, sinPitch * cosYaw, cosPitch];
    const eye = target.map((value, axis) => value - forward[axis] * distance);
    return { eye, forward, right, up, width, height, focal: height * 1.2, near: distance / 1000 };
  }

  const dot = (a, b) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];

  function sizeOnScreen(node, view) {
    const away = node.middle.map((value, axis) => value - view.eye[axis]);
    const depth = dot(away, view.forward);
    if (depth < -node.radius) return 0;
    const reach = (half) => (node.radius * Math.hypot(view.focal, half)) / view.focal;
    const beside = Math.abs(dot(away, view.right)) - (Math.max(depth, 0) * view.width) / 2 / view.focal;
    const above = Math.abs(dot(away, view.up)) - (Math.max(depth, 0) * view.height) / 2 / view.focal;
    if (beside > reach(view.width / 2) || above > reach(view.height / 2)) return 0;
    return (node.width * view.focal) / Math.max(depth - node.radius, view.near);
  }

  function choose(nodes, view, budget, finest = 1.2) {
    const heap = [];
    const swap = (a, b) => { [heap[a], heap[b]] = [heap[b], heap[a]]; };
    const offer = (index) => {
      const size = sizeOnScreen(nodes[index], view);
      if (size === 0) return;
      let at = heap.push({ index, size }) - 1;
      while (at > 0 && heap[(at - 1) >> 1].size < heap[at].size) { swap(at, (at - 1) >> 1); at = (at - 1) >> 1; }
    };
    const take = () => {
      const first = heap[0];
      const last = heap.pop();
      if (heap.length === 0) return first;
      heap[0] = last;
      for (let at = 0; ;) {
        let large = at;
        for (const child of [2 * at + 1, 2 * at + 2]) if (child < heap.length && heap[child].size > heap[large].size) large = child;
        if (large === at) return first;
        swap(at, large);
        at = large;
      }
    };
    const chosen = [];
    let points = 0;
    if (nodes.length > 0) offer(0);
    while (heap.length > 0) {
      const { index, size } = take();
      const node = nodes[index];
      if (points + node.count > budget) break;
      points += node.count;
      chosen.push(index);
      if (size / Math.sqrt(Math.max(node.count, 1)) > finest) node.children.forEach(offer);
    }
    return { chosen, points, spacing: spacings(nodes, chosen) };
  }

  function spacings(nodes, chosen) {
    const below = new Map();
    for (const index of [...chosen].reverse()) {
      const { count, parent } = nodes[index];
      below.set(index, (below.get(index) ?? 0) + count);
      if (parent >= 0) below.set(parent, (below.get(parent) ?? 0) + below.get(index));
    }
    const above = new Map();
    const apart = new Map();
    for (const index of chosen) {
      const { count, parent, width } = nodes[index];
      const share = parent < 0 ? 0 : above.get(parent) / 4;
      above.set(index, share + count);
      apart.set(index, width / Math.sqrt(Math.max(share + below.get(index), 1)));
    }
    return apart;
  }

  function decode(text, node) {
    const bytes = bytesOf(text);
    const words = new DataView(bytes.buffer);
    const { count } = node;
    const stride = bytes.length / count;
    const wide = stride === 13 ? 3 : 2;
    const at = new Float32Array(count * 3);
    const paint = new Uint8Array(count * 4);
    const step = node.width / 2 ** (BITS - node.level);
    for (let point = 0; point < count; point += 1) {
      const from = point * stride;
      for (let axis = 0; axis < 3; axis += 1) {
        const place = from + axis * wide;
        const steps = words.getUint16(place, true) + (wide === 3 ? bytes[place + 2] * 65536 : 0);
        at[point * 3 + axis] = node.start[axis] + steps * step;
      }
      for (let part = 0; part < 4; part += 1) paint[point * 4 + part] = bytes[from + 3 * wide + part];
    }
    return { count, at, paint, tint: new Uint32Array(count), mode: "" };
  }

  const packed = ([red, green, blue]) => ((255 << 24) | (blue << 16) | (green << 8) | red) >>> 0;

  function ramp(part) {
    const place = Math.min(Math.max(part, 0), 1) * (RAMP.length - 1);
    const from = Math.min(Math.floor(place), RAMP.length - 2);
    return RAMP[from].map((value, index) => Math.round(value + (RAMP[from + 1][index] - value) * (place - from)));
  }

  const heights = Array.from({ length: 256 }, (_, index) => packed(ramp(index / 255)));

  function tint(tile, mode, facts) {
    if (tile.mode === mode) return;
    tile.mode = mode;
    const { count, at, paint } = tile;
    const tall = Math.max(facts.highest[2] - facts.lowest[2], 1e-9);
    for (let point = 0; point < count; point += 1) {
      const from = point * 4;
      if (mode === "colour") tile.tint[point] = packed(paint.subarray(from, from + 3));
      else if (mode === "height") tile.tint[point] = heights[Math.min(255, Math.max(0, Math.round((at[point * 3 + 2] / tall) * 255)))];
      else if (mode === "class") tile.tint[point] = packed(CLASSES[paint[from + 3]] ?? GREY);
      else {
        const light = Math.sqrt((paint[from] + paint[from + 1] * 256) / Math.max(facts.strongest, 1));
        const value = Math.round(40 + 215 * Math.min(light, 1));
        tile.tint[point] = packed([value, value, value]);
      }
    }
  }

  function paper(width, height) {
    return { width, height, colour: new Uint32Array(width * height), depth: new Float32Array(width * height), light: new Float32Array(width * height) };
  }

  function draw(page, tiles, view, background) {
    const { width, height, colour, depth } = page;
    colour.fill(background);
    depth.fill(Infinity);
    const { eye, forward, right, up, focal, near } = view;
    for (const { tile, apart } of tiles) {
      const { at, tint: shades, count } = tile;
      const spacing = apart * focal * 1.2;
      for (let point = 0; point < count; point += 1) {
        const x = at[point * 3] - eye[0];
        const y = at[point * 3 + 1] - eye[1];
        const z = at[point * 3 + 2] - eye[2];
        const far = x * forward[0] + y * forward[1] + z * forward[2];
        if (far < near) continue;
        const scale = focal / far;
        const size = Math.min(7, Math.max(1, Math.ceil(spacing / far)));
        const left = Math.round(width / 2 + (x * right[0] + y * right[1]) * scale - size / 2);
        const top = Math.round(height / 2 - (x * up[0] + y * up[1] + z * up[2]) * scale - size / 2);
        if (left <= -size || top <= -size || left >= width || top >= height) continue;
        const shade = shades[point];
        for (let row = Math.max(top, 0); row < Math.min(top + size, height); row += 1) {
          for (let column = Math.max(left, 0); column < Math.min(left + size, width); column += 1) {
            const pixel = row * width + column;
            if (far < depth[pixel]) { depth[pixel] = far; colour[pixel] = shade; }
          }
        }
      }
    }
    shadeEdges(page);
  }

  function shadeEdges({ width, height, colour, depth, light }) {
    for (let pixel = 0; pixel < depth.length; pixel += 1) light[pixel] = Math.log(depth[pixel]);
    for (let row = 1; row < height - 1; row += 1) {
      for (let column = 1; column < width - 1; column += 1) {
        const pixel = row * width + column;
        const own = light[pixel];
        if (own === Infinity) continue;
        const behind = Math.max(0, own - light[pixel - 1]) + Math.max(0, own - light[pixel + 1])
          + Math.max(0, own - light[pixel - width]) + Math.max(0, own - light[pixel + width]);
        if (behind < 0.0005) continue;
        const part = Math.max(0.35, Math.exp(-behind * 25));
        const value = colour[pixel];
        colour[pixel] = packed([(value & 255) * part, ((value >> 8) & 255) * part, ((value >> 16) & 255) * part].map(Math.round));
      }
    }
  }

  function pick({ width, height, depth }, view, left, top, reach = 6) {
    let best = null;
    for (let row = Math.max(0, top - reach); row <= Math.min(height - 1, top + reach); row += 1) {
      for (let column = Math.max(0, left - reach); column <= Math.min(width - 1, left + reach); column += 1) {
        const far = depth[row * width + column];
        if (far === Infinity) continue;
        const away = Math.hypot(row - top, column - left);
        if (!best || away < best.away) best = { away, far, row, column };
      }
    }
    if (!best) return null;
    const across = ((best.column - width / 2) * best.far) / view.focal;
    const above = ((height / 2 - best.row) * best.far) / view.focal;
    return [0, 1, 2].map((axis) => view.eye[axis] + view.forward[axis] * best.far + view.right[axis] * across + view.up[axis] * above);
  }

  class Tiles {
    constructor(most) {
      this.most = most;
      this.points = 0;
      this.held = new Map();
    }

    get(index) {
      const tile = this.held.get(index);
      if (tile) {
        this.held.delete(index);
        this.held.set(index, tile);
      }
      return tile;
    }

    put(index, tile, needed) {
      if (this.held.has(index)) return;
      for (const [old, { count }] of this.held) {
        if (this.points + tile.count <= this.most) break;
        if (needed.has(old)) continue;
        this.held.delete(old);
        this.points -= count;
      }
      if (this.points + tile.count > this.most) return;
      this.held.set(index, tile);
      this.points += tile.count;
    }
  }

  return { readTree, camera, choose, decode, tint, paper, draw, pick, Tiles, packed };
})();
