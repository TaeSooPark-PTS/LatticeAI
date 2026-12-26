import {
  BufferAttribute,
  BufferGeometry,
  DynamicDrawUsage,
  Group,
  IcosahedronGeometry,
  InstancedBufferAttribute,
  InstancedMesh,
  LineBasicMaterial,
  LineSegments,
  MeshLambertMaterial,
  OctahedronGeometry,
  Points,
  ShaderMaterial,
} from "three";
import { FULL_LIMIT, SIMPLE_LIMIT, type LevelCounts, type Levels } from "./cells";
import type { GraphModel } from "./graphModel";

export const LINK_LIMIT = 20_000;

const VERTEX = `
attribute float aSize;
varying vec3 vTint;
uniform float uPixels;
void main() {
  vTint = color;
  vec4 view = modelViewMatrix * vec4(position, 1.0);
  gl_Position = projectionMatrix * view;
  gl_PointSize = clamp(2.0 * aSize * uPixels / max(0.05, -view.z), 1.5, 24.0);
}`;
const FRAGMENT = `
varying vec3 vTint;
void main() {
  if (length(gl_PointCoord - 0.5) > 0.5) discard;
  gl_FragColor = vec4(vTint, 1.0);
}`;

function instanced(geometry: BufferGeometry, limit: number) {
  const mesh = new InstancedMesh(geometry, new MeshLambertMaterial(), limit);
  mesh.instanceMatrix.setUsage(DynamicDrawUsage);
  mesh.instanceColor = new InstancedBufferAttribute(new Float32Array(limit * 3), 3).setUsage(DynamicDrawUsage);
  mesh.frustumCulled = false;
  mesh.count = 0;
  return mesh;
}

export class NodeMeshes {
  readonly group = new Group();
  readonly levels: Levels;
  readonly full = instanced(new IcosahedronGeometry(1, 2), FULL_LIMIT);
  readonly simple = instanced(new OctahedronGeometry(1, 1), SIMPLE_LIMIT);
  readonly dots: Points<BufferGeometry, ShaderMaterial>;
  readonly lines: LineSegments<BufferGeometry, LineBasicMaterial>;

  private place: BufferAttribute;

  constructor(private model: GraphModel) {
    this.place = new BufferAttribute(model.position, 3).setUsage(DynamicDrawUsage);
    this.levels = {
      full: new Uint32Array(FULL_LIMIT),
      simple: new Uint32Array(SIMPLE_LIMIT),
      dots: new Uint32Array(model.count),
    };
    const cloud = new BufferGeometry();
    cloud.setAttribute("position", this.place);
    cloud.setAttribute("color", new BufferAttribute(model.color, 3).setUsage(DynamicDrawUsage));
    cloud.setAttribute("aSize", new BufferAttribute(model.size, 1).setUsage(DynamicDrawUsage));
    cloud.setIndex(new BufferAttribute(this.levels.dots, 1).setUsage(DynamicDrawUsage));
    this.dots = new Points(cloud, new ShaderMaterial({
      vertexShader: VERTEX,
      fragmentShader: FRAGMENT,
      vertexColors: true,
      uniforms: { uPixels: { value: 1 } },
    }));
    this.dots.frustumCulled = false;
    const net = new BufferGeometry();
    net.setAttribute("position", this.place);
    net.setIndex(new BufferAttribute(new Uint32Array(model.links.length), 1).setUsage(DynamicDrawUsage));
    this.lines = new LineSegments(net, new LineBasicMaterial({ transparent: true, depthWrite: false }));
    this.lines.frustumCulled = false;
    this.group.add(this.lines, this.dots, this.simple, this.full);
  }

  modelChanged(): number {
    this.place.clearUpdateRanges();
    for (const name of ["position", "color", "aSize"]) this.dots.geometry.getAttribute(name).needsUpdate = true;
    const { links, shown } = this.model;
    const index = this.lines.geometry.index!;
    const target = index.array as Uint32Array;
    const stride = Math.max(1, Math.ceil(links.length / 2 / LINK_LIMIT));
    let used = 0;
    for (let at = 0; at < links.length; at += stride * 2) {
      const a = this.model.anchor(links[at]!);
      const b = this.model.anchor(links[at + 1]!);
      if (a === b || !shown[a] || !shown[b]) continue;
      target[used] = a;
      target[used + 1] = b;
      used += 2;
    }
    index.needsUpdate = true;
    this.lines.geometry.setDrawRange(0, used);
    this.lines.material.opacity = Math.max(0.03, Math.min(0.2, 90 / Math.max(1, used)));
    return used / 2;
  }

  moved(indexes: number[]) {
    for (const index of indexes) this.place.addUpdateRange(index * 3, 3);
    this.place.needsUpdate = true;
  }

  show(counts: LevelCounts, pixels: number) {
    this.fill(this.full, this.levels.full, counts.full);
    this.fill(this.simple, this.levels.simple, counts.simple);
    this.dots.geometry.setDrawRange(0, counts.dots);
    const index = this.dots.geometry.index!;
    index.clearUpdateRanges();
    index.addUpdateRange(0, counts.dots);
    index.needsUpdate = true;
    this.dots.material.uniforms.uPixels!.value = pixels;
  }

  dispose() {
    for (const mesh of [this.full, this.simple]) {
      mesh.geometry.dispose();
      (mesh.material as MeshLambertMaterial).dispose();
      mesh.dispose();
    }
    for (const item of [this.dots, this.lines]) {
      item.geometry.dispose();
      item.material.dispose();
    }
  }

  private fill(mesh: InstancedMesh, indexes: Uint32Array, count: number) {
    const matrix = mesh.instanceMatrix.array;
    const tint = mesh.instanceColor!.array;
    const { position, size, color } = this.model;
    for (let at = 0; at < count; at += 1) {
      const index = indexes[at]!;
      const scale = size[index]!;
      const to = at * 16;
      matrix[to] = scale;
      matrix[to + 5] = scale;
      matrix[to + 10] = scale;
      matrix[to + 15] = 1;
      for (let axis = 0; axis < 3; axis += 1) {
        matrix[to + 12 + axis] = position[index * 3 + axis]!;
        tint[at * 3 + axis] = color[index * 3 + axis]!;
      }
    }
    mesh.count = count;
    for (const attribute of [mesh.instanceMatrix, mesh.instanceColor!]) {
      attribute.clearUpdateRanges();
      attribute.addUpdateRange(0, count * attribute.itemSize);
      attribute.needsUpdate = true;
    }
  }
}
