import { AmbientLight, DirectionalLight, Frustum, Matrix4, PerspectiveCamera, Scene, Vector3, WebGLRenderer } from "three";
import type { Brain3DPoint } from "@/features/brain3d/brainGrowth";
import { LabelOverlay } from "@/features/brain3d/labelOverlay";
import { FrameLoop } from "@/lib/frameLoop";
import { buildCells, chooseVisible, stretchCell, type CellGrid, type LevelCounts } from "./cells";
import type { GraphModel } from "./graphModel";
import { NodeMeshes } from "./nodeMeshes";

export const VISIBLE_BUDGETS = [10_000, 25_000, 50_000, 100_000] as const;
export const FRAME_BUDGETS = [0, 15, 30, 60] as const;
export type SceneStats = LevelCounts & { links: number };
export type SceneBudget = { nodes: number; fps: number; rotate: boolean };

const FIELD_OF_VIEW = 44;
const LABELS = 40;
const PICK_PIXELS = 6;
const CLICK_DISTANCE = 4;
const ROTATE_SPEED = 0.00012;
const EMPTY: LevelCounts = { full: 0, simple: 0, dots: 0, visible: 0, inView: 0 };

type Drag = { pointer: number; x: number; y: number; node: number; moved: boolean };

export class ManipulationScene {
  stats: SceneStats = { ...EMPTY, links: 0 };
  private renderer: WebGLRenderer;
  private scene = new Scene();
  private camera = new PerspectiveCamera(FIELD_OF_VIEW, 1, 0.05, 200);
  private meshes: NodeMeshes;
  private overlay: LabelOverlay;
  private grid: CellGrid;
  private stale = true;
  private yaw = 0.35;
  private pitch = 0.22;
  private distance = 9;
  private target = new Vector3();
  private height = 1;
  private frustum = new Frustum();
  private planes = new Float32Array(24);
  private projection = new Matrix4();
  private lastFrame = 0;
  private drag: Drag | null = null;
  private loop: FrameLoop;
  private observer = new ResizeObserver(() => this.resize());

  constructor(
    private container: HTMLElement,
    private model: GraphModel,
    private names: { group: (count: number) => string },
    private budget: SceneBudget,
    private events: { changed: () => void; drawn: (stats: SceneStats) => void; lost: () => void },
  ) {
    this.renderer = new WebGLRenderer({ alpha: true, antialias: true, powerPreference: "high-performance" });
    this.meshes = new NodeMeshes(model);
    this.grid = buildCells(model.position, model.size, model.shown);
    const sun = new DirectionalLight(0xffffff, 1.6);
    sun.position.set(2, 4, 5);
    this.scene.add(new AmbientLight(0xffffff, 1.7), sun, this.meshes.group);
    const canvas = this.renderer.domElement;
    canvas.className = "brain-3d-canvas-element";
    container.appendChild(canvas);
    this.overlay = new LabelOverlay(container);
    canvas.addEventListener("pointerdown", this.press);
    canvas.addEventListener("pointermove", this.hover);
    canvas.addEventListener("pointerup", this.release);
    canvas.addEventListener("pointercancel", this.release);
    canvas.addEventListener("wheel", this.wheel, { passive: false });
    canvas.addEventListener("webglcontextlost", this.lost);
    this.loop = new FrameLoop((now) => this.draw(now), budget.fps, budget.rotate);
    this.fit();
    this.resize();
    this.observer.observe(container);
  }

  setBudget(budget: SceneBudget) {
    this.budget = budget;
    this.stale = true;
    this.lastFrame = 0;
    this.loop.setRate(budget.fps, budget.rotate);
  }

  refresh() {
    this.stale = true;
    this.loop.invalidate();
  }

  orbit(yaw: number, pitch: number, zoom = 1) {
    this.yaw += yaw;
    this.pitch = Math.max(-1.45, Math.min(1.45, this.pitch + pitch));
    this.distance = Math.max(0.4, Math.min(80, this.distance * zoom));
    this.loop.invalidate();
  }

  fit() {
    const { position, shown } = this.model;
    const low = new Vector3(Infinity, Infinity, Infinity);
    const high = low.clone().negate();
    const point = new Vector3();
    for (let index = 0; index < shown.length; index += 1) {
      if (!shown[index]) continue;
      point.fromArray(position, index * 3);
      low.min(point);
      high.max(point);
    }
    const reach = low.x <= high.x ? low.distanceTo(high) / 2 : 1;
    if (low.x <= high.x) this.target.addVectors(low, high).multiplyScalar(0.5);
    this.distance = Math.max(1, reach / Math.sin(FIELD_OF_VIEW * Math.PI / 360));
    this.loop.invalidate();
  }

  dispose() {
    this.loop.stop();
    this.observer.disconnect();
    const canvas = this.renderer.domElement;
    canvas.removeEventListener("pointerdown", this.press);
    canvas.removeEventListener("pointermove", this.hover);
    canvas.removeEventListener("pointerup", this.release);
    canvas.removeEventListener("pointercancel", this.release);
    canvas.removeEventListener("wheel", this.wheel);
    canvas.removeEventListener("webglcontextlost", this.lost);
    this.overlay.dispose();
    this.meshes.dispose();
    this.renderer.dispose();
    this.renderer.forceContextLoss();
    canvas.remove();
  }

  private resize() {
    const width = Math.max(1, this.container.clientWidth);
    this.height = Math.max(1, this.container.clientHeight);
    this.camera.aspect = width / this.height;
    this.camera.updateProjectionMatrix();
    this.renderer.setPixelRatio(Math.min(window.devicePixelRatio, 1.5));
    this.renderer.setSize(width, this.height, false);
    this.loop.invalidate();
  }

  private pixelsPerUnit() {
    return this.height / (2 * Math.tan(FIELD_OF_VIEW * Math.PI / 360));
  }

  private draw(now: number) {
    if (this.budget.rotate && this.budget.fps > 0 && !this.drag) {
      this.yaw += Math.min(100, this.lastFrame ? now - this.lastFrame : 0) * ROTATE_SPEED;
    }
    this.lastFrame = now;
    if (this.stale) this.rebuild();
    this.camera.position.setFromSphericalCoords(this.distance, Math.PI / 2 - this.pitch, this.yaw).add(this.target);
    this.camera.lookAt(this.target);
    this.camera.updateMatrixWorld();
    this.projection.multiplyMatrices(this.camera.projectionMatrix, this.camera.matrixWorldInverse);
    this.frustum.setFromProjectionMatrix(this.projection);
    this.frustum.planes.forEach((plane, index) => {
      plane.normal.toArray(this.planes, index * 4);
      this.planes[index * 4 + 3] = plane.constant;
    });
    const { x, y, z } = this.camera.position;
    const lens = { planes: this.planes, eye: [x, y, z] as const, pixels: this.pixelsPerUnit() };
    const counts = chooseVisible(this.grid, lens, this.budget.nodes, this.meshes.levels);
    this.meshes.show(counts, this.pixelsPerUnit() * this.renderer.getPixelRatio());
    this.renderer.render(this.scene, this.camera);
    this.overlay.update(this.camera, this.meshes.group.matrixWorld, this.container.clientWidth, this.height);
    this.stats = { ...counts, links: this.stats.links };
    this.events.drawn(this.stats);
  }

  private rebuild() {
    this.stale = false;
    const { model } = this;
    this.grid = buildCells(model.position, model.size, model.shown);
    this.stats.links = this.meshes.modelChanged();
    const best: Array<{ index: number; weight: number }> = [];
    for (let index = 0; index < model.count; index += 1) {
      if (!model.shown[index]) continue;
      const weight = this.weigh(index);
      if (best.length < LABELS || weight > best.at(-1)!.weight) {
        const at = best.findIndex((entry) => entry.weight < weight);
        best.splice(at < 0 ? best.length : at, 0, { index, weight });
        if (best.length > LABELS) best.pop();
      }
    }
    const names = new Map<string, string>();
    const points = best.map(({ index, weight }): Brain3DPoint => {
      const { point } = model.nodes[index]!;
      const size = model.groupSize(index);
      names.set(point.id, size > 1 ? `${point.label} · ${this.names.group(size)}` : point.label);
      const [x, y, z] = model.position.subarray(index * 3, index * 3 + 3);
      return { ...point, x: x!, y: y!, z: z!, importance: weight };
    });
    const [chosen] = model.selected;
    this.overlay.setLabels(points, names, chosen === undefined ? null : model.nodes[chosen]!.point.id);
  }

  private weigh(index: number) {
    const { model } = this;
    return model.nodes[index]!.point.importance + (model.selected.has(index) ? 4 : 0) + (model.groupSize(index) > 1 ? 2 : 0);
  }

  private pick(clientX: number, clientY: number): number {
    const box = this.renderer.domElement.getBoundingClientRect();
    const x = clientX - box.left;
    const y = clientY - box.top;
    const { model, meshes } = this;
    const m = this.projection.elements;
    const pixels = this.pixelsPerUnit();
    let found = -1;
    let nearest = Infinity;
    const width = box.width;
    const height = box.height;
    for (const [indexes, count] of [
      [meshes.levels.full, this.stats.full],
      [meshes.levels.simple, this.stats.simple],
      [meshes.levels.dots, this.stats.dots],
    ] as const) {
      for (let at = 0; at < count; at += 1) {
        const index = indexes[at]!;
        const px = model.position[index * 3]!;
        const py = model.position[index * 3 + 1]!;
        const pz = model.position[index * 3 + 2]!;
        const depth = m[3]! * px + m[7]! * py + m[11]! * pz + m[15]!;
        if (depth <= 0 || depth >= nearest) continue;
        const sx = ((m[0]! * px + m[4]! * py + m[8]! * pz + m[12]!) / depth + 1) * width / 2;
        const sy = (1 - (m[1]! * px + m[5]! * py + m[9]! * pz + m[13]!) / depth) * height / 2;
        if (Math.hypot(sx - x, sy - y) > Math.max(PICK_PIXELS, model.size[index]! * pixels / depth)) continue;
        nearest = depth;
        found = index;
      }
    }
    return found;
  }

  private press = (event: PointerEvent) => {
    if (event.button !== 0 || this.drag) return;
    this.drag = {
      pointer: event.pointerId,
      x: event.clientX,
      y: event.clientY,
      node: this.pick(event.clientX, event.clientY),
      moved: false,
    };
    this.overlay.hideTooltip();
    this.renderer.domElement.setPointerCapture?.(event.pointerId);
  };

  private hover = (event: PointerEvent) => {
    const { drag } = this;
    if (!drag) {
      this.describe(event);
      return;
    }
    if (drag.pointer !== event.pointerId) return;
    const dx = event.clientX - drag.x;
    const dy = event.clientY - drag.y;
    if (!drag.moved && Math.hypot(dx, dy) < CLICK_DISTANCE) return;
    drag.moved = true;
    drag.x = event.clientX;
    drag.y = event.clientY;
    if (drag.node < 0) {
      this.orbit(-dx * 0.006, dy * 0.006);
      return;
    }
    const point = new Vector3().fromArray(this.model.position, drag.node * 3).applyMatrix4(this.camera.matrixWorldInverse);
    const unit = -point.z / this.pixelsPerUnit();
    const step = new Vector3(dx * unit, -dy * unit, 0).applyQuaternion(this.camera.quaternion);
    const moved = this.model.move(drag.node, [step.x, step.y, step.z]);
    for (const index of moved) stretchCell(this.grid, index, this.model.position, this.model.size);
    this.meshes.moved(moved);
    this.loop.invalidate();
  };

  private release = (event: PointerEvent) => {
    const { drag } = this;
    if (drag?.pointer !== event.pointerId) return;
    this.drag = null;
    if (!drag.moved && event.type === "pointerup") {
      if (event.shiftKey && drag.node >= 0) this.model.toggle(drag.node);
      else this.model.select(drag.node < 0 ? [] : [drag.node]);
    }
    if (!drag.moved || drag.node >= 0) {
      if (drag.moved) this.model.refresh();
      this.refresh();
    }
    this.events.changed();
  };

  private describe(event: PointerEvent) {
    const index = this.pick(event.clientX, event.clientY);
    if (index < 0) {
      this.overlay.hideTooltip();
      return;
    }
    const box = this.renderer.domElement.getBoundingClientRect();
    this.overlay.showTooltip(this.model.nodes[index]!.point.label, event.clientX - box.left, event.clientY - box.top);
  }

  private wheel = (event: WheelEvent) => {
    event.preventDefault();
    this.orbit(0, 0, Math.exp(event.deltaY * 0.0015));
  };

  private lost = (event: Event) => {
    event.preventDefault();
    this.loop.stop();
    this.events.lost();
  };
}
