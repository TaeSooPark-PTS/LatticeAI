import * as THREE from "three";
import { EffectComposer } from "three/examples/jsm/postprocessing/EffectComposer.js";
import { RenderPass } from "three/examples/jsm/postprocessing/RenderPass.js";
import { UnrealBloomPass } from "three/examples/jsm/postprocessing/UnrealBloomPass.js";
import {
  computeBrainGrowth,
  type Brain3DEdgeInput,
  type Brain3DPoint,
  type BrainGrowthMetrics,
  type FiringTrace,
} from "./brainGrowth";
import { LabelOverlay } from "./labelOverlay";
import { DustLayer } from "./DustLayer";
import { GraphLayer, DENSE_GRAPH_MIN_NODES } from "./GraphLayer";
import { scenePalette } from "./scenePalette";
import { SceneAssetLoader } from "./SceneAssetLoader";
import { StudioEnvironment } from "./StudioEnvironment";
import { VolumetricCoreLayer } from "./VolumetricCoreLayer";
import { CommunityLayer } from "./CommunityLayer";
import { SpatialCamera, type CameraPreset } from "./SpatialCamera";
import { OutputPass } from "three/examples/jsm/postprocessing/OutputPass.js";
import type { Quality } from "../shell/useSpatialLayout";
import type { CommunityHull } from "./spatialLayout";

export type Brain3DSceneOptions = {
  container: HTMLElement;
  isDark: boolean;
  ambientOnly: boolean;
  reducedMotion: boolean;
  quality?: Quality;
  onSelectNode?: (nodeId: string | null) => void;
  onContextLost?: () => void;
  onContextRestored?: () => void;
};

export class Brain3DSceneController {
  private container: HTMLElement;
  private renderer: THREE.WebGLRenderer;
  private scene = new THREE.Scene();
  private camera: THREE.PerspectiveCamera;
  private composer: EffectComposer | null = null;
  private bloomPass: UnrealBloomPass | null = null;
  private palette = scenePalette();
  private assets = new SceneAssetLoader();
  private studio: StudioEnvironment;
  private graph: GraphLayer;
  private core: VolumetricCoreLayer;
  private communities = new CommunityLayer(this.assets);
  readonly orbit: SpatialCamera;
  private quality: Quality;
  private dense: boolean;
  private dust = new DustLayer(this.scene);
  private growth: BrainGrowthMetrics = computeBrainGrowth(0, 0);
  private activityIntensity = 0.6;
  private isDark: boolean;
  private ambientOnly: boolean;
  private reducedMotion: boolean;
  private onSelectNode?: Brain3DSceneOptions["onSelectNode"];
  private overlay: LabelOverlay | null = null;
  private labels: ReadonlyMap<string, string> = new Map();
  private rafId = 0;
  private destroyed = false;
  private clock = new THREE.Timer();
  private raycaster = new THREE.Raycaster();
  private pointer = new THREE.Vector2();
  private dragging = false;
  private dragMoved = false;
  private lastX = 0;
  private lastY = 0;
  private pendingHover: { clientX: number; clientY: number } | null = null;
  private pixelRatio: number;
  private resizeObserver: ResizeObserver | null = null;

  constructor(private options: Brain3DSceneOptions) {
    this.container = options.container;
    this.isDark = options.isDark;
    this.ambientOnly = options.ambientOnly;
    this.quality = options.quality ?? "balanced";
    this.dense = this.quality === "dense";
    this.reducedMotion = options.reducedMotion || this.quality === "reduced";
    this.onSelectNode = options.onSelectNode;

    const width = Math.max(160, this.container.clientWidth || 320);
    const height = Math.max(160, this.container.clientHeight || 240);

    this.scene.fog = new THREE.FogExp2(this.palette.stage, this.ambientOnly ? 0.045 : 0.055);

    this.camera = new THREE.PerspectiveCamera(44, width / height, 0.1, 80);
    this.orbit = new SpatialCamera(this.camera, this.reducedMotion, this.palette.duration);

    this.renderer = new THREE.WebGLRenderer({
      antialias: !this.ambientOnly,
      alpha: true,
      powerPreference: this.ambientOnly ? "low-power" : "high-performance",
    });
    this.studio = new StudioEnvironment(this.scene, this.renderer, this.palette, this.isDark);
    this.dense ||= this.studio.software;
    this.pixelRatio = this.resolution();
    this.renderer.setPixelRatio(this.pixelRatio);
    this.renderer.setSize(width, height, false);

    const canvas = this.renderer.domElement;
    canvas.className = "brain-3d-canvas-element";
    this.container.appendChild(canvas);

    this.graph = new GraphLayer(this.isDark, this.palette, this.assets, this.dense);
    this.core = new VolumetricCoreLayer(this.assets, "brain-core", this.palette);
    this.core.group.scale.setScalar(this.ambientOnly ? 1.35 : 0.46);
    this.graph.brainGroup.add(this.core.group, this.communities.group);
    this.scene.add(this.graph.brainGroup);

    if (!this.ambientOnly) {
      if (!this.reducedMotion && !this.dense) {
        try {
          const composer = new EffectComposer(this.renderer);
          composer.addPass(new RenderPass(this.scene, this.camera));
          const bloomPass = new UnrealBloomPass(new THREE.Vector2(width, height), this.isDark ? 0.58 : 0.24, 0.42, 0.35);
          composer.addPass(bloomPass);
          composer.addPass(new OutputPass());
          this.bloomPass = bloomPass;
          this.composer = composer;
        } catch {
          this.composer = null;
        }
      }
      this.overlay = new LabelOverlay(this.container);
      this.bindEvents(canvas);
    }
    canvas.addEventListener("webglcontextlost", this.handleContextLost);
    canvas.addEventListener("webglcontextrestored", this.handleContextRestored);

    if (typeof ResizeObserver !== "undefined") {
      this.resizeObserver = new ResizeObserver(() => this.resize());
      this.resizeObserver.observe(this.container);
    }

    this.startLoop();
  }

  private bindEvents(canvas: HTMLCanvasElement): void {
    canvas.addEventListener("pointerdown", this.handlePointerDown);
    window.addEventListener("pointermove", this.handlePointerMove);
    window.addEventListener("pointerup", this.handlePointerUp);
    window.addEventListener("pointercancel", this.handlePointerCancel);
    canvas.addEventListener("wheel", this.handleWheel, { passive: false });
    canvas.addEventListener("pointermove", this.handleHover);
    canvas.addEventListener("pointerleave", this.handleHoverEnd);
  }

  private handleContextLost = (event: Event): void => {
    event.preventDefault();
    window.cancelAnimationFrame(this.rafId);
    this.rafId = 0;
    this.handleHoverEnd();
    this.options.onContextLost?.();
  };

  private handleContextRestored = (): void => {
    if (this.destroyed || this.rafId) return;
    this.clock.reset();
    this.startLoop();
    this.options.onContextRestored?.();
  };

  private pickPoint(clientX: number, clientY: number): { point: Brain3DPoint; x: number; y: number } | null {
    if (!this.graph.nodeMesh) return null;
    const rect = this.renderer.domElement.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return null;
    const x = clientX - rect.left;
    const y = clientY - rect.top;
    this.pointer.x = (x / rect.width) * 2 - 1;
    this.pointer.y = -(y / rect.height) * 2 + 1;
    this.raycaster.setFromCamera(this.pointer, this.camera);
    const instanceId = this.raycaster.intersectObject(this.graph.nodeMesh, false)[0]?.instanceId;
    const point = typeof instanceId === "number" ? this.graph.points[instanceId] : undefined;
    return point ? { point, x, y } : null;
  }

  private handleHover = (event: PointerEvent): void => {
    this.pendingHover = { clientX: event.clientX, clientY: event.clientY };
  };

  private handleHoverEnd = (): void => {
    this.pendingHover = null;
    this.overlay?.hideTooltip();
  };

  private flushHover(): void {
    if (!this.pendingHover) return;
    const { clientX, clientY } = this.pendingHover;
    this.pendingHover = null;
    const hit = this.dragging ? null : this.pickPoint(clientX, clientY);
    if (hit) this.overlay?.showTooltip(hit.point.label, hit.x, hit.y);
    else this.overlay?.hideTooltip();
  }

  private handlePointerDown = (event: PointerEvent): void => {
    this.orbit.cancel();
    this.dragging = true;
    this.dragMoved = false;
    this.lastX = event.clientX;
    this.lastY = event.clientY;
  };

  private handlePointerMove = (event: PointerEvent): void => {
    if (!this.dragging) return;
    const dx = event.clientX - this.lastX;
    const dy = event.clientY - this.lastY;
    if (Math.abs(dx) + Math.abs(dy) > 3) this.dragMoved = true;
    this.lastX = event.clientX;
    this.lastY = event.clientY;
    this.orbit.drag(dx, dy);
  };

  private handlePointerUp = (event: PointerEvent): void => {
    if (!this.dragging) return;
    this.dragging = false;
    if (this.dragMoved || !this.onSelectNode) return;
    const hit = this.pickPoint(event.clientX, event.clientY);
    if (hit) this.onSelectNode(hit.point.id);
  };

  private handlePointerCancel = (): void => {
    this.dragging = false;
  };

  private handleWheel = (event: WheelEvent): void => {
    event.preventDefault();
    this.orbit.zoom(event.deltaY);
  };

  public resize(): void {
    if (this.destroyed) return;
    const width = Math.max(160, this.container.clientWidth || 320);
    const height = Math.max(160, this.container.clientHeight || 240);
    this.camera.aspect = width / height;
    this.camera.updateProjectionMatrix();
    this.renderer.setSize(width, height, false);
    this.composer?.setSize(width, height);
  }

  public setTheme(isDark: boolean): void {
    if (this.isDark === isDark) return;
    this.isDark = isDark;
    this.palette = scenePalette();
    this.scene.fog = new THREE.FogExp2(this.palette.stage, this.ambientOnly ? 0.045 : 0.055);
    this.studio.theme(this.palette, isDark);
    this.core.theme(this.palette);
    this.graph.theme(isDark, this.palette);
    if (this.bloomPass) this.bloomPass.strength = isDark ? 0.58 : 0.24;
    this.dust.update(this.growth.dustCount, this.isDark, this.palette.active);
  }

  private resolution() {
    if (this.studio.software) return 0.5;
    return Math.min(window.devicePixelRatio || 1, this.dense ? 0.75 : this.quality === "high" ? 2 : 1.25);
  }

  public updateGraph(
    points: Brain3DPoint[],
    edges: Brain3DEdgeInput[],
    growth: BrainGrowthMetrics,
    showSuperseded: boolean,
    hulls: CommunityHull[] = [],
  ): void {
    this.growth = growth;
    this.dense = this.studio.software || this.quality === "dense" || points.length >= DENSE_GRAPH_MIN_NODES;
    this.graph.updateGraph(points, edges, growth, showSuperseded, this.dense);
    this.communities.update(hulls, growth.scale);
    const pixelRatio = this.resolution();
    if (pixelRatio !== this.pixelRatio) {
      this.pixelRatio = pixelRatio;
      this.renderer.setPixelRatio(pixelRatio);
      this.composer?.setPixelRatio(pixelRatio);
    }
    this.dust.update(this.growth.dustCount, this.isDark, this.palette.active);
    this.rebuildLabels();
  }

  public setLabels(labels: ReadonlyMap<string, string>): void {
    this.labels = labels;
    this.rebuildLabels();
  }

  private rebuildLabels(): void {
    this.overlay?.setLabels(this.graph.points, this.labels, this.graph.selectedId);
  }

  public setSelection(selectedId: string | null): void {
    this.graph.select(selectedId);
    if (selectedId) {
      const target = this.graph.pointIndex.get(selectedId);
      if (target) this.orbit.preset("focus", target);
    } else {
      this.orbit.preset("overview", undefined, this.ambientOnly);
    }
    this.rebuildLabels();
  }

  public setFiring(trace: FiringTrace | null, intensity: number): void {
    this.activityIntensity = Math.max(0.35, Math.min(1.4, intensity));
    this.graph.fire(trace);
    this.core.theme(this.palette, Boolean(trace));
  }

  public setPreset(name: CameraPreset): void {
    this.orbit.preset(name, this.graph.pointIndex.get(this.graph.selectedId ?? ""));
  }

  public resetCamera(): void {
    this.orbit.preset("overview", undefined, this.ambientOnly);
  }

  private startLoop(): void {
    let nextFrame = 0;
    const tick = (now: number) => {
      if (this.destroyed) return;
      this.rafId = window.requestAnimationFrame(tick);
      if (now < nextFrame) return;
      if (this.studio.software) nextFrame = now + 1000 / 24;
      this.clock.update();
      const dt = Math.min(0.05, this.clock.getDelta());
      const elapsed = this.clock.getElapsed();

      this.orbit.update(dt, (this.ambientOnly ? 0.14 : 0.065) * this.activityIntensity);

      if (!this.reducedMotion) {
        const baseScale = this.growth.scale;
        const breathe = 1 + Math.sin(elapsed * (1.2 + this.activityIntensity * 0.6)) * 0.018;
        this.graph.brainGroup.scale.setScalar(baseScale * breathe);
        if (this.dust.points) {
          this.dust.points.rotation.y = elapsed * 0.025;
        }
        this.graph.tick(elapsed, this.activityIntensity);
      }
      if (this.composer && this.isDark && !this.dense) {
        this.composer.render();
      } else {
        this.renderer.render(this.scene, this.camera);
      }
      this.flushHover();
      if (this.overlay) {
        const { clientWidth, clientHeight } = this.renderer.domElement;
        this.overlay.update(
          this.camera,
          this.graph.brainGroup.matrixWorld,
          clientWidth || this.container.clientWidth,
          clientHeight || this.container.clientHeight,
        );
      }
    };
    this.rafId = window.requestAnimationFrame(tick);
  }

  public dispose(): void {
    this.destroyed = true;
    this.clock.dispose();
    window.cancelAnimationFrame(this.rafId);
    this.resizeObserver?.disconnect();
    const canvas = this.renderer.domElement;
    canvas.removeEventListener("pointerdown", this.handlePointerDown);
    window.removeEventListener("pointermove", this.handlePointerMove);
    window.removeEventListener("pointerup", this.handlePointerUp);
    window.removeEventListener("pointercancel", this.handlePointerCancel);
    canvas.removeEventListener("wheel", this.handleWheel);
    canvas.removeEventListener("pointermove", this.handleHover);
    canvas.removeEventListener("pointerleave", this.handleHoverEnd);
    canvas.removeEventListener("webglcontextlost", this.handleContextLost);
    canvas.removeEventListener("webglcontextrestored", this.handleContextRestored);
    this.overlay?.dispose();
    this.graph.dispose();
    this.core.dispose();
    this.communities.dispose();
    this.assets.dispose();
    this.studio.dispose();
    this.composer?.passes.forEach((pass) => pass.dispose());
    this.composer?.dispose();
    this.dust.dispose();
    this.renderer.dispose();
    this.renderer.forceContextLoss();
    canvas.remove();
  }
}
