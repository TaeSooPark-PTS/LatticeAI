"use strict";

const multiply = (a, b) => {
  const out = new Float32Array(16);
  for (let column = 0; column < 4; column += 1) {
    for (let row = 0; row < 4; row += 1) {
      let sum = 0;
      for (let at = 0; at < 4; at += 1) sum += a[at * 4 + row] * b[column * 4 + at];
      out[column * 4 + row] = sum;
    }
  }
  return out;
};
const apply = (m, [x, y, z], w = 1) => [0, 1, 2, 3].map((row) => m[row] * x + m[4 + row] * y + m[8 + row] * z + m[12 + row] * w);
const perspective = (angle, aspect, near, far) => {
  const scale = 1 / Math.tan(angle / 2);
  return new Float32Array([scale / aspect, 0, 0, 0, 0, scale, 0, 0, 0, 0, (far + near) / (near - far), -1, 0, 0, 2 * far * near / (near - far), 0]);
};
const placed = (x, y, z, size = 1) => new Float32Array([size, 0, 0, 0, 0, size, 0, 0, 0, 0, size, 0, x, y, z, 1]);
const turned = (yaw, pitch) => {
  const [cy, sy, cp, sp] = [Math.cos(yaw), Math.sin(yaw), Math.cos(pitch), Math.sin(pitch)];
  return new Float32Array([cy, sp * sy, -cp * sy, 0, 0, cp, sp, 0, sy, -sp * cy, cp * cy, 0, 0, 0, 0, 1]);
};

const DOTS = [`#version 300 es
uniform mat4 view, projection; uniform float tall;
in vec3 at; in float size; in vec4 color; out vec4 shade;
void main() {
  vec4 seen = view * vec4(at, 1.0);
  gl_Position = projection * seen;
  float scale = length(view[0].xyz);
  gl_PointSize = clamp(size * scale * projection[1][1] * tall / gl_Position.w, 3.0, 256.0);
  shade = color;
}`, `#version 300 es
precision mediump float; in vec4 shade; out vec4 color;
void main() {
  vec2 at = gl_PointCoord * 2.0 - 1.0; float far = dot(at, at);
  if (far > 1.0) discard;
  color = vec4(shade.rgb * (1.15 - 0.45 * far), shade.a);
}`];
const LINES = [`#version 300 es
uniform mat4 view, projection; in vec3 at; in vec4 color; out vec4 shade;
void main() { gl_Position = projection * view * vec4(at, 1.0); shade = color; }`, `#version 300 es
precision mediump float; in vec4 shade; out vec4 color; void main() { color = shade; }`];
const TEXTS = [`#version 300 es
uniform mat4 view, projection; uniform vec3 at; uniform vec2 half_size, lift; uniform vec4 part;
in vec2 corner; out vec2 spot;
void main() {
  vec4 seen = view * vec4(at, 1.0);
  seen.xy += (corner * half_size + lift) * length(view[0].xyz);
  gl_Position = projection * seen;
  spot = part.xy + (corner * vec2(0.5, -0.5) + 0.5) * part.zw;
}`, `#version 300 es
precision mediump float; uniform sampler2D words; in vec2 spot; out vec4 color;
void main() { color = texture(words, spot); if (color.a < 0.02) discard; }`];

const SHEET = [1024, 2048];
const LINE = 64;

class Painter {
  constructor(gl) {
    this.gl = gl;
    [this.dots, this.lines, this.texts] = [DOTS, LINES, TEXTS].map((both) => this.program(...both));
    this.dotShape = this.shape(this.dots, [["at", 3], ["size", 1], ["color", 4]]);
    this.lineShape = this.shape(this.lines, [["at", 3], ["color", 4]]);
    this.cornerShape = this.shape(this.texts, [["corner", 2]]);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.cornerShape.buffer);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);
    this.sheet = Object.assign(document.createElement("canvas"), { width: SHEET[0], height: SHEET[1] });
    this.texture = gl.createTexture();
    this.shown = [];
    this.last = "";
  }

  program(vertex, fragment) {
    const { gl } = this;
    const program = gl.createProgram();
    for (const [kind, source] of [[gl.VERTEX_SHADER, vertex], [gl.FRAGMENT_SHADER, fragment]]) {
      const shader = gl.createShader(kind);
      gl.shaderSource(shader, source);
      gl.compileShader(shader);
      gl.attachShader(program, shader);
    }
    gl.linkProgram(program);
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(program));
    return program;
  }

  shape(program, fields) {
    const { gl } = this;
    const array = gl.createVertexArray();
    const buffer = gl.createBuffer();
    gl.bindVertexArray(array);
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
    const stride = fields.reduce((sum, [, size]) => sum + size, 0) * 4;
    let start = 0;
    for (const [name, size] of fields) {
      const place = gl.getAttribLocation(program, name);
      gl.enableVertexAttribArray(place);
      gl.vertexAttribPointer(place, size, gl.FLOAT, false, stride, start);
      start += size * 4;
    }
    return { array, buffer, stride, count: 0 };
  }

  fill(shape, numbers) {
    const { gl } = this;
    gl.bindBuffer(gl.ARRAY_BUFFER, shape.buffer);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(numbers), gl.DYNAMIC_DRAW);
    shape.count = numbers.length * 4 / shape.stride;
  }

  write(texts) {
    const words = JSON.stringify(texts.map(({ text }) => text));
    if (words !== this.last) {
      this.last = words;
      const pen = this.sheet.getContext("2d");
      pen.clearRect(0, 0, ...SHEET);
      pen.font = "600 38px system-ui, sans-serif";
      pen.textBaseline = "middle";
      this.places = texts.slice(0, SHEET[1] / LINE).map(({ text }, row) => {
        let shown = text;
        while (shown.length > 2 && pen.measureText(shown).width > SHEET[0] - 40) shown = `${shown.slice(0, -2).trimEnd()}…`;
        const wide = Math.ceil(pen.measureText(shown).width) + 32;
        pen.fillStyle = "rgba(13, 19, 27, 0.82)";
        pen.beginPath();
        pen.roundRect(2, row * LINE + 4, wide, LINE - 8, 14);
        pen.fill();
        pen.fillStyle = "#eaf0f7";
        pen.fillText(shown, 18, row * LINE + LINE / 2 + 2);
        return [0, row * LINE / SHEET[1], (wide + 4) / SHEET[0], LINE / SHEET[1]];
      });
      const { gl } = this;
      gl.bindTexture(gl.TEXTURE_2D, this.texture);
      gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, false);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, this.sheet);
      gl.generateMipmap(gl.TEXTURE_2D);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
    }
    this.shown = texts.slice(0, this.places.length);
  }

  use(program, view, projection) {
    const { gl } = this;
    gl.useProgram(program);
    gl.uniformMatrix4fv(gl.getUniformLocation(program, "view"), false, view);
    gl.uniformMatrix4fv(gl.getUniformLocation(program, "projection"), false, projection);
    return (name) => gl.getUniformLocation(program, name);
  }

  eye(view, projection, tall) {
    const { gl } = this;
    gl.enable(gl.DEPTH_TEST);
    gl.enable(gl.BLEND);
    gl.blendFuncSeparate(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA, gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
    this.use(this.lines, view, projection);
    gl.bindVertexArray(this.lineShape.array);
    gl.drawArrays(gl.LINES, 0, this.lineShape.count);
    gl.uniform1f(this.use(this.dots, view, projection)("tall"), tall);
    gl.bindVertexArray(this.dotShape.array);
    gl.drawArrays(gl.POINTS, 0, this.dotShape.count);
    gl.disable(gl.DEPTH_TEST);
    const place = this.use(this.texts, view, projection);
    gl.bindVertexArray(this.cornerShape.array);
    gl.bindTexture(gl.TEXTURE_2D, this.texture);
    this.shown.forEach(({ at, lift, tall: high }, index) => {
      const part = this.places[index];
      const wide = high * (part[2] * SHEET[0]) / (part[3] * SHEET[1]);
      gl.uniform3fv(place("at"), at);
      gl.uniform2f(place("half_size"), wide, high);
      gl.uniform2f(place("lift"), 0, lift);
      gl.uniform4fv(place("part"), part);
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    });
  }
}
