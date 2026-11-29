import * as THREE from "three";
import { EffectComposer } from "three/examples/jsm/postprocessing/EffectComposer.js";
import { RenderPass } from "three/examples/jsm/postprocessing/RenderPass.js";
import { UnrealBloomPass } from "three/examples/jsm/postprocessing/UnrealBloomPass.js";
import {
  computeBrainGrowth,
  computeOneHopHighlight,
  type Brain3DEdgeInput,
  type Brain3DPoint,
  type BrainGrowthMetrics,
  type FiringTrace,
} from "./brainGrowth";
import { LabelOverlay } from "./labelOverlay";
import { createDustMaterial, createSparkMaterial, createSynapseEdgeMaterial } from "./brainShaders";

export type Brain3DSceneOptions = {
  container: HTMLElement;
  isDark: boolean;
  ambientOnly: boolean;
  reducedMotion: boolean;
  onSelectNode?: (nodeId: string | null) => void;
  onContextLost?: () => void;
  onContextRestored?: () => void;
};

const DENSE_GRAPH_MIN_NODES = 250;

type SparkSlot = {
  ax: number;
  ay: number;
  az: number;
  bx: number;
  by: number;
  bz: number;
  phase: number;
  speed: number;
  color: THREE.Color;
};

export class Brain3DSceneController {
  private container: HTMLElement;
  private renderer: THREE.WebGLRenderer;
  private scene: THREE.Scene;
  private camera: THREE.PerspectiveCamera;
  private composer: EffectComposer | null = null;
  private bloomPass: UnrealBloomPass | null = null;
  private ambientLight: THREE.AmbientLight;
  private brainGroup: THREE.Group;
  private nodeMesh: THREE.InstancedMesh | null = null;
  private edgeLines: THREE.LineSegments | null = null;
  private edgeMaterial: THREE.ShaderMaterial;
  private sparkPoints: THREE.Points | null = null;
  private sparkMaterial: THREE.ShaderMaterial;
  private dustPoints: THREE.Points | null = null;
  private points: Brain3DPoint[] = [];
  private pointIndex = new Map<string, Brain3DPoint>();
  private edges: Brain3DEdgeInput[] = [];
  private sparkSlots: SparkSlot[] = [];
  private growth: BrainGrowthMetrics = computeBrainGrowth(0, 0);
  private selectedId: string | null = null;
  private showSuperseded = true;
  private firingTrace: FiringTrace | null = null;
  private activityIntensity = 0.6;
  private isDark: boolean;
  private ambientOnly: boolean;
  private reducedMotion: boolean;
  private onSelectNode?: (nodeId: string | null) => void;
  private onContextLost?: () => void;
  private onContextRestored?: () => void;
  private overlay: LabelOverlay | null = null;
  private labels: ReadonlyMap<string, string> = new Map();
  private rafId = 0;
  private destroyed = false;
  private clock = new THREE.Clock();
  private raycaster = new THREE.Raycaster();
  private pointer = new THREE.Vector2();
  private dragging = false;
  private dragMoved = false;
  private lastX = 0;
  private lastY = 0;
  private pendingHover: { clientX: number; clientY: number } | null = null;
  private yaw = 0.35;
  private pitch = 0.22;
  private targetYaw = 0.35;
  private targetPitch = 0.22;
  private distance = 8.4;
  private targetDistance = 8.4;
  private lookTarget = new THREE.Vector3(0, 0, 0);
  private desiredLookTarget = new THREE.Vector3(0, 0, 0);
  private pixelRatio = 1;
  private resizeObserver: ResizeObserver | null = null;

  constructor(options: Brain3DSceneOptions) {
    this.container = options.container;
    this.isDark = options.isDark;
    this.ambientOnly = options.ambientOnly;
    this.reducedMotion = options.reducedMotion;
    this.onSelectNode = options.onSelectNode;
    this.onContextLost = options.onContextLost;
    this.onContextRestored = options.onContextRestored;

    const width = Math.max(160, this.container.clientWidth || 320);
    const height = Math.max(160, this.container.clientHeight || 240);

    this.scene = new THREE.Scene();
    const fogColor = this.isDark ? 0x060a14 : 0xf2f5fb;
    this.scene.fog = new THREE.FogExp2(fogColor, this.ambientOnly ? 0.045 : 0.055);

    this.camera = new THREE.PerspectiveCamera(44, width / height, 0.1, 80);
    this.camera.position.set(0, 1.1, this.distance);

    this.renderer = new THREE.WebGLRenderer({
      antialias: !this.ambientOnly,
      alpha: true,
      powerPreference: this.ambientOnly ? "low-power" : "high-performance",
    });
    this.pixelRatio = Math.min(window.devicePixelRatio || 1, 2);
    this.renderer.setPixelRatio(this.pixelRatio);
    this.renderer.setSize(width, height);
    this.renderer.toneMapping = THREE.ACESFilmicToneMapping;
    this.renderer.toneMappingExposure = this.isDark ? 1.18 : 1.0;

    const canvas = this.renderer.domElement;
    canvas.className = "brain-3d-canvas-element";
    canvas.style.width = "100%";
    canvas.style.height = "100%";
    canvas.style.display = "block";
    this.container.appendChild(canvas);

    this.ambientLight = new THREE.AmbientLight(this.isDark ? 0xb4d0ff : 0xffffff, this.isDark ? 0.95 : 1.15);
    this.scene.add(this.ambientLight);
    const keyLight = new THREE.PointLight(0x38bdf8, 2.2, 32);
    keyLight.position.set(6, 5, 7);
    this.scene.add(keyLight);
    const rimLight = new THREE.PointLight(0xa78bfa, 1.8, 30);
    rimLight.position.set(-6, -3, -5);
    this.scene.add(rimLight);

    this.brainGroup = new THREE.Group();
    this.scene.add(this.brainGroup);

    this.edgeMaterial = createSynapseEdgeMaterial(this.isDark);
    this.sparkMaterial = createSparkMaterial(this.isDark);

    if (!this.ambientOnly) {
      try {
        const composer = new EffectComposer(this.renderer);
        composer.addPass(new RenderPass(this.scene, this.camera));
        const bloomPass = new UnrealBloomPass(new THREE.Vector2(width, height), this.isDark ? 0.58 : 0.24, 0.42, 0.35);
        composer.addPass(bloomPass);
        this.bloomPass = bloomPass;
        this.composer = composer;
      } catch {
        this.composer = null;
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
    this.onContextLost?.();
  };

  private handleContextRestored = (): void => {
    if (this.destroyed || this.rafId) return;
    this.clock.getDelta();
    this.startLoop();
    this.onContextRestored?.();
  };

  private pickPoint(clientX: number, clientY: number): { point: Brain3DPoint; x: number; y: number } | null {
    if (!this.nodeMesh) return null;
    const rect = this.renderer.domElement.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return null;
    const x = clientX - rect.left;
    const y = clientY - rect.top;
    this.pointer.x = (x / rect.width) * 2 - 1;
    this.pointer.y = -(y / rect.height) * 2 + 1;
    this.raycaster.setFromCamera(this.pointer, this.camera);
    const instanceId = this.raycaster.intersectObject(this.nodeMesh, false)[0]?.instanceId;
    const point = typeof instanceId === "number" ? this.points[instanceId] : undefined;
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
    this.targetYaw -= dx * 0.007;
    this.targetPitch = Math.max(-1.15, Math.min(1.15, this.targetPitch + dy * 0.006));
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
    this.targetDistance = Math.max(3.2, Math.min(18, this.targetDistance + event.deltaY * 0.005));
  };

  public resize(): void {
    if (this.destroyed) return;
    const width = Math.max(160, this.container.clientWidth || 320);
    const height = Math.max(160, this.container.clientHeight || 240);
    this.camera.aspect = width / height;
    this.camera.updateProjectionMatrix();
    this.renderer.setSize(width, height);
    this.composer?.setSize(width, height);
  }

  public setTheme(isDark: boolean): void {
    if (this.isDark === isDark) return;
    this.isDark = isDark;
    this.scene.fog = new THREE.FogExp2(isDark ? 0x060a14 : 0xf2f5fb, this.ambientOnly ? 0.045 : 0.055);
    this.edgeMaterial.uniforms.uBaseOpacity!.value = isDark ? 0.34 : 0.28;
    this.edgeMaterial.uniforms.uGlowStrength!.value = isDark ? 1.35 : 0.95;
    this.edgeMaterial.blending = isDark ? THREE.AdditiveBlending : THREE.NormalBlending;
    this.edgeMaterial.needsUpdate = true;
    this.renderer.toneMappingExposure = isDark ? 1.18 : 1.0;
    this.ambientLight.color.setHex(isDark ? 0xb4d0ff : 0xffffff);
    this.ambientLight.intensity = isDark ? 0.95 : 1.15;
    this.sparkMaterial.uniforms.uSize!.value = isDark ? 18.0 : 14.0;
    if (this.bloomPass) this.bloomPass.strength = isDark ? 0.58 : 0.24;
    this.rebuildNodes();
    this.rebuildDust();
  }

  public updateGraph(
    points: Brain3DPoint[],
    edges: Brain3DEdgeInput[],
    growth: BrainGrowthMetrics,
    showSuperseded: boolean,
  ): void {
    this.points = showSuperseded ? points : points.filter((p) => !p.superseded);
    const pixelRatio = Math.min(window.devicePixelRatio || 1, this.points.length >= DENSE_GRAPH_MIN_NODES ? 0.75 : 2);
    if (pixelRatio !== this.pixelRatio) {
      this.pixelRatio = pixelRatio;
      this.renderer.setPixelRatio(pixelRatio);
    }
    this.pointIndex = new Map(this.points.map((p) => [p.id, p]));
    this.edges = edges.filter((e) => this.pointIndex.has(e.source) && this.pointIndex.has(e.target));
    this.growth = growth;
    this.showSuperseded = showSuperseded;
    this.rebuildNodes();
    this.rebuildEdges();
    this.rebuildSparks();
    this.rebuildDust();
    this.rebuildLabels();
  }

  public setLabels(labels: ReadonlyMap<string, string>): void {
    this.labels = labels;
    this.rebuildLabels();
  }

  private rebuildLabels(): void {
    this.overlay?.setLabels(this.points, this.labels, this.selectedId);
  }

  public setSelection(selectedId: string | null): void {
    this.selectedId = selectedId;
    if (selectedId) {
      const target = this.pointIndex.get(selectedId);
      if (target) {
        this.desiredLookTarget.set(target.x, target.y, target.z);
        this.targetDistance = Math.min(this.targetDistance, 5.2);
      }
    } else {
      this.desiredLookTarget.set(0, 0, 0);
      this.targetDistance = this.ambientOnly ? 9.6 : 8.4;
    }
    this.rebuildNodes();
    this.rebuildEdges();
    this.rebuildLabels();
  }

  public setFiring(trace: FiringTrace | null, intensity: number): void {
    this.firingTrace = trace;
    this.activityIntensity = Math.max(0.35, Math.min(1.4, intensity));
    this.rebuildNodes();
    this.rebuildEdges();
    this.rebuildSparks();
  }

  public resetCamera(): void {
    this.desiredLookTarget.set(0, 0, 0);
    this.targetYaw = 0.35;
    this.targetPitch = 0.22;
    this.targetDistance = this.ambientOnly ? 9.6 : 8.4;
  }

  private releaseNodeMesh(mesh: THREE.InstancedMesh): void {
    mesh.geometry.dispose();
    (mesh.material as THREE.Material).dispose();
    mesh.dispose();
  }

  private rebuildNodes(): void {
    const count = this.points.length;
    if (this.nodeMesh && this.nodeMesh.count !== count) {
      this.brainGroup.remove(this.nodeMesh);
      this.releaseNodeMesh(this.nodeMesh);
      this.nodeMesh = null;
    }
    if (!count) return;

    if (!this.nodeMesh) {
      const dense = count >= DENSE_GRAPH_MIN_NODES;
      const geometry = dense
        ? new THREE.IcosahedronGeometry(1, 1)
        : new THREE.SphereGeometry(1, 14, 14);
      const material = dense
        ? new THREE.MeshBasicMaterial()
        : new THREE.MeshStandardMaterial({ roughness: 0.25, metalness: 0.15 });
      this.nodeMesh = new THREE.InstancedMesh(geometry, material, count);
      this.nodeMesh.instanceMatrix.setUsage(THREE.DynamicDrawUsage);
      this.brainGroup.add(this.nodeMesh);
    }
    const mesh = this.nodeMesh;
    if (mesh.material instanceof THREE.MeshStandardMaterial) {
      mesh.material.emissive.setHex(this.isDark ? 0x0ea5e9 : 0x2563eb);
      mesh.material.emissiveIntensity = this.growth.luminosity * (this.isDark ? 0.55 : 0.2);
    }
    const highlight = computeOneHopHighlight(this.selectedId, this.edges);
    const firingNodes = new Set(this.firingTrace?.nodeIds ?? []);
    const matrix = new THREE.Matrix4();
    const color = new THREE.Color();
    const dimColor = new THREE.Color(this.isDark ? 0x1e293b : 0x94a3b8);

    for (let i = 0; i < count; i += 1) {
      const point = this.points[i]!;
      const isSelected = point.id === this.selectedId;
      const isNeighbor = highlight.has(point.id);
      const isFiring = firingNodes.has(point.id);
      const dimmed = Boolean(this.selectedId && !isNeighbor);
      const scaleFactor = point.radius
        * (isSelected ? 1.85 : isFiring ? 1.55 : point.recent ? 1.22 : 1)
        * (dimmed ? 0.62 : 1);

      matrix.makeScale(scaleFactor, scaleFactor, scaleFactor);
      matrix.setPosition(point.x, point.y, point.z);
      mesh.setMatrixAt(i, matrix);

      color.setHex(point.colorHex);
      if (isFiring) {
        color.lerp(new THREE.Color(0x67e8f9), 0.55);
      } else if (point.superseded && this.showSuperseded) {
        color.lerp(dimColor, 0.72);
      } else if (dimmed) {
        color.lerp(dimColor, 0.78);
      } else if (point.recent) {
        color.offsetHSL(0, 0.08, 0.12);
      }
      mesh.setColorAt(i, color);
    }

    mesh.instanceMatrix.needsUpdate = true;
    mesh.instanceColor!.needsUpdate = true;
    mesh.boundingSphere = null;
  }

  private rebuildEdges(): void {
    const vertexCount = this.edges.length * 2;
    if (this.edgeLines && this.edgeLines.geometry.getAttribute("position").count !== vertexCount) {
      this.brainGroup.remove(this.edgeLines);
      this.edgeLines.geometry.dispose();
      this.edgeLines = null;
    }
    if (!vertexCount) return;

    if (!this.edgeLines) {
      const geometry = new THREE.BufferGeometry();
      for (const [name, itemSize] of [["position", 3], ["color", 3], ["aPulse", 1], ["aAlpha", 1]] as const) {
        const attribute = new THREE.BufferAttribute(new Float32Array(vertexCount * itemSize), itemSize);
        geometry.setAttribute(name, attribute.setUsage(THREE.DynamicDrawUsage));
      }
      this.edgeLines = new THREE.LineSegments(geometry, this.edgeMaterial);
      this.brainGroup.add(this.edgeLines);
    }
    const geometry = this.edgeLines.geometry;
    const position = geometry.getAttribute("position") as THREE.BufferAttribute;
    const color = geometry.getAttribute("color") as THREE.BufferAttribute;
    const pulseBuffer = geometry.getAttribute("aPulse") as THREE.BufferAttribute;
    const alphaBuffer = geometry.getAttribute("aAlpha") as THREE.BufferAttribute;
    const highlight = computeOneHopHighlight(this.selectedId, this.edges);
    const firingEdgeKeys = new Set(
      (this.firingTrace?.edges ?? []).flatMap((e) => [`${e.source}->${e.target}`, `${e.target}->${e.source}`]),
    );
    const firingNodes = new Set(this.firingTrace?.nodeIds ?? []);
    const cA = new THREE.Color();
    const cB = new THREE.Color();

    let offset = 0;
    for (let i = 0; i < this.edges.length; i += 1) {
      const edge = this.edges[i]!;
      const src = this.pointIndex.get(edge.source)!;
      const dst = this.pointIndex.get(edge.target)!;

      const isFiring = firingEdgeKeys.has(`${edge.source}->${edge.target}`)
        || (firingNodes.has(edge.source) && firingNodes.has(edge.target));
      const isFocused = Boolean(
        this.selectedId && (edge.source === this.selectedId || edge.target === this.selectedId),
      );
      const isDimmed = Boolean(
        this.selectedId && !(highlight.has(edge.source) && highlight.has(edge.target)),
      );

      cA.setHex(isFiring ? 0x38bdf8 : src.colorHex);
      cB.setHex(isFiring ? 0xc084fc : dst.colorHex);
      const pulse = isFiring ? 1.0 : isFocused ? 0.72 : 0.0;
      const alpha = isFiring ? 1.0 : isFocused ? 0.95 : isDimmed ? 0.14 : (src.superseded || dst.superseded ? 0.25 : 0.75);

      position.setXYZ(offset, src.x, src.y, src.z);
      color.setXYZ(offset, cA.r, cA.g, cA.b);
      pulseBuffer.setX(offset, pulse);
      alphaBuffer.setX(offset, alpha);
      offset += 1;

      position.setXYZ(offset, dst.x, dst.y, dst.z);
      color.setXYZ(offset, cB.r, cB.g, cB.b);
      pulseBuffer.setX(offset, pulse);
      alphaBuffer.setX(offset, alpha);
      offset += 1;
    }

    for (const attribute of [position, color, pulseBuffer, alphaBuffer]) {
      attribute.needsUpdate = true;
    }
    geometry.boundingSphere = null;
  }

  private rebuildSparks(): void {
    if (this.sparkPoints) {
      this.brainGroup.remove(this.sparkPoints);
      this.sparkPoints.geometry.dispose();
      this.sparkPoints = null;
    }
    this.sparkSlots = [];

    const activeEdges = this.firingTrace?.edges.length
      ? this.firingTrace.edges
      : this.edges.slice(0, Math.min(28, this.edges.length));

    for (let i = 0; i < activeEdges.length; i += 1) {
      const edge = activeEdges[i]!;
      const src = this.pointIndex.get(edge.source);
      const dst = this.pointIndex.get(edge.target);
      if (!src || !dst) continue;
      this.sparkSlots.push({
        ax: src.x,
        ay: src.y,
        az: src.z,
        bx: dst.x,
        by: dst.y,
        bz: dst.z,
        phase: (i * 0.27) % 1,
        speed: this.firingTrace?.edges.length ? 0.65 : 0.22,
        color: new THREE.Color(i % 2 === 0 ? 0x38bdf8 : 0xc084fc),
      });
    }

    if (this.sparkSlots.length === 0) return;

    const count = this.sparkSlots.length;
    const positions = new Float32Array(count * 3);
    const colors = new Float32Array(count * 3);
    const intensities = new Float32Array(count);

    for (let i = 0; i < count; i += 1) {
      const slot = this.sparkSlots[i]!;
      positions[i * 3] = slot.ax;
      positions[i * 3 + 1] = slot.ay;
      positions[i * 3 + 2] = slot.az;
      colors[i * 3] = slot.color.r;
      colors[i * 3 + 1] = slot.color.g;
      colors[i * 3 + 2] = slot.color.b;
      intensities[i] = this.firingTrace ? 1.0 : 0.55;
    }

    const geometry = new THREE.BufferGeometry();
    geometry.setAttribute("position", new THREE.BufferAttribute(positions, 3));
    geometry.setAttribute("color", new THREE.BufferAttribute(colors, 3));
    geometry.setAttribute("aIntensity", new THREE.BufferAttribute(intensities, 1));
    this.sparkPoints = new THREE.Points(geometry, this.sparkMaterial);
    this.brainGroup.add(this.sparkPoints);
  }

  private rebuildDust(): void {
    if (this.dustPoints) {
      this.scene.remove(this.dustPoints);
      this.dustPoints.geometry.dispose();
      (this.dustPoints.material as THREE.Material).dispose();
      this.dustPoints = null;
    }
    const count = this.growth.dustCount;
    const positions = new Float32Array(count * 3);
    for (let i = 0; i < count; i += 1) {
      const angle = i * 2.39996;
      const radius = 3.2 + (i % 17) * 0.34;
      positions[i * 3] = Math.cos(angle) * radius;
      positions[i * 3 + 1] = ((i % 23) - 11) * 0.28;
      positions[i * 3 + 2] = Math.sin(angle) * radius;
    }
    const geometry = new THREE.BufferGeometry();
    geometry.setAttribute("position", new THREE.BufferAttribute(positions, 3));
    this.dustPoints = new THREE.Points(geometry, createDustMaterial(this.isDark));
    this.scene.add(this.dustPoints);
  }

  private startLoop(): void {
    const tick = () => {
      if (this.destroyed) return;
      this.rafId = window.requestAnimationFrame(tick);
      const dt = Math.min(0.05, this.clock.getDelta());
      const elapsed = this.clock.elapsedTime;

      if (!this.dragging && !this.reducedMotion) {
        this.targetYaw += dt * (this.ambientOnly ? 0.14 : 0.065) * this.activityIntensity;
      }

      const damp = 1 - Math.exp(-6.5 * dt);
      this.yaw += (this.targetYaw - this.yaw) * damp;
      this.pitch += (this.targetPitch - this.pitch) * damp;
      this.distance += (this.targetDistance - this.distance) * damp;
      this.lookTarget.lerp(this.desiredLookTarget, damp);

      const cx = this.lookTarget.x + Math.sin(this.yaw) * Math.cos(this.pitch) * this.distance;
      const cy = this.lookTarget.y + Math.sin(this.pitch) * this.distance;
      const cz = this.lookTarget.z + Math.cos(this.yaw) * Math.cos(this.pitch) * this.distance;
      this.camera.position.set(cx, cy, cz);
      this.camera.lookAt(this.lookTarget);

      if (!this.reducedMotion) {
        const baseScale = this.growth.scale;
        const breathe = 1 + Math.sin(elapsed * (1.2 + this.activityIntensity * 0.6)) * 0.018;
        this.brainGroup.scale.setScalar(baseScale * breathe);
        if (this.dustPoints) {
          this.dustPoints.rotation.y = elapsed * 0.025;
        }
      }

      this.edgeMaterial.uniforms.uTime!.value = elapsed;

      if (this.sparkPoints && this.sparkSlots.length > 0 && !this.reducedMotion) {
        const posAttr = this.sparkPoints.geometry.getAttribute("position") as THREE.BufferAttribute;
        for (let i = 0; i < this.sparkSlots.length; i += 1) {
          const slot = this.sparkSlots[i]!;
          const t = (slot.phase + elapsed * slot.speed * this.activityIntensity) % 1;
          posAttr.setXYZ(
            i,
            slot.ax + (slot.bx - slot.ax) * t,
            slot.ay + (slot.by - slot.ay) * t,
            slot.az + (slot.bz - slot.az) * t,
          );
        }
        posAttr.needsUpdate = true;
      }

      if (this.composer && this.isDark && this.points.length < DENSE_GRAPH_MIN_NODES) {
        this.composer.render();
      } else {
        this.renderer.render(this.scene, this.camera);
      }
      this.flushHover();
      if (this.overlay) {
        const { clientWidth, clientHeight } = this.renderer.domElement;
        this.overlay.update(
          this.camera,
          this.brainGroup.matrixWorld,
          clientWidth || this.container.clientWidth,
          clientHeight || this.container.clientHeight,
        );
      }
    };
    this.rafId = window.requestAnimationFrame(tick);
  }

  public dispose(): void {
    this.destroyed = true;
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
    if (this.nodeMesh) this.releaseNodeMesh(this.nodeMesh);
    this.composer?.passes.forEach((pass) => pass.dispose());
    this.composer?.dispose();
    if (this.edgeLines) this.edgeLines.geometry.dispose();
    if (this.sparkPoints) this.sparkPoints.geometry.dispose();
    if (this.dustPoints) {
      this.dustPoints.geometry.dispose();
      (this.dustPoints.material as THREE.Material).dispose();
    }
    this.edgeMaterial.dispose();
    this.sparkMaterial.dispose();
    this.renderer.dispose();
    this.renderer.forceContextLoss();
    canvas.remove();
  }
}
