const CadView = (() => {
  const readLines = (text, counts) => {
    const bytes = Uint8Array.from(atob(text), (letter) => letter.charCodeAt(0));
    const places = new Float32Array(bytes.buffer);
    let start = 0;
    return counts.map((count) => {
      const line = places.subarray(start * 3, (start + count) * 3);
      start += count;
      return line;
    });
  };

  const looks = { front: [0, 0], right: [Math.PI / 2, 0], top: [0, Math.PI / 2], slanted: [0.65, 0.5] };

  const camera = ({ yaw, pitch }) => {
    const [cy, sy, cp, sp] = [Math.cos(yaw), Math.sin(yaw), Math.cos(pitch), Math.sin(pitch)];
    return { right: [cy, sy, 0], up: [-sy * sp, cy * sp, cp], toward: [sy * cp, -cy * cp, sp] };
  };

  const along = (axis, x, y, z) => axis[0] * x + axis[1] * y + axis[2] * z;

  const project = (lines, view, middle) => {
    const { right, up, toward } = camera(view);
    let [near, far] = [-Infinity, Infinity];
    const flat = lines.map((line) => {
      const out = new Float32Array(line.length);
      for (let at = 0; at < line.length; at += 3) {
        const [x, y, z] = [line[at] - middle[0], line[at + 1] - middle[1], line[at + 2] - middle[2]];
        out[at] = along(right, x, y, z);
        out[at + 1] = along(up, x, y, z);
        out[at + 2] = along(toward, x, y, z);
        near = Math.max(near, out[at + 2]);
        far = Math.min(far, out[at + 2]);
      }
      return out;
    });
    return { flat, near, far };
  };

  const LAYERS = 6;

  const draw = (surface, { flat, near, far }, { width, height, scale, shift, ink }) => {
    const layers = Array.from({ length: LAYERS }, () => []);
    const range = near - far || 1;
    for (const line of flat) {
      let depth = 0;
      for (let at = 2; at < line.length; at += 3) depth += line[at];
      const place = (depth / (line.length / 3) - far) / range;
      layers[Math.min(LAYERS - 1, Math.floor(place * LAYERS))].push(line);
    }
    surface.clearRect(0, 0, width, height);
    surface.lineWidth = 1.6;
    surface.lineJoin = "round";
    surface.strokeStyle = ink;
    layers.forEach((layer, index) => {
      surface.globalAlpha = 0.35 + (0.65 * (index + 1)) / LAYERS;
      surface.beginPath();
      for (const line of layer) {
        for (let at = 0; at < line.length; at += 3) {
          const x = width / 2 + shift[0] + line[at] * scale;
          const y = height / 2 + shift[1] - line[at + 1] * scale;
          if (at === 0) surface.moveTo(x, y);
          else surface.lineTo(x, y);
        }
      }
      surface.stroke();
    });
    surface.globalAlpha = 1;
  };

  const readSize = (text) => {
    const own = text.trim();
    if (own === "") return null;
    const number = Number(own.replace(",", "."));
    return Number.isFinite(number) ? number : own;
  };

  return { readLines, looks, camera, project, draw, readSize };
})();
