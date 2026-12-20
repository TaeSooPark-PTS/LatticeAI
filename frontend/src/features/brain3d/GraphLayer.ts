import * as THREE from "three";
import {
  computeBrainGrowth,
  computeOneHopHighlight,
  type Brain3DEdgeInput,
  type Brain3DPoint,
  type BrainGrowthMetrics,
  type FiringTrace,
} from "./brainGrowth";
import { createSynapseEdgeMaterial } from "./brainShaders";
import { RetrievalTraceLayer } from "./RetrievalTraceLayer";
import type { Palette } from "./scenePalette";
import type { SceneAssetLoader } from "./SceneAssetLoader";

export const DENSE_GRAPH_MIN_NODES = 250;

export class GraphLayer {
  readonly brainGroup = new THREE.Group();
  private trace: RetrievalTraceLayer;
  private sculpture?: THREE.BufferGeometry;
  nodeMesh: THREE.InstancedMesh | null = null;
  private edgeLines: THREE.LineSegments | null = null;
  private edgeMaterial: THREE.ShaderMaterial;
  points: Brain3DPoint[] = [];
  pointIndex = new Map<string, Brain3DPoint>();
  private edges: Brain3DEdgeInput[] = [];
  private growth: BrainGrowthMetrics = computeBrainGrowth(0, 0);
  selectedId: string | null = null;
  private showSuperseded = true;
  private firingTrace: FiringTrace | null = null;

  constructor(private isDark: boolean, private palette: Palette, assets: SceneAssetLoader, private dense: boolean) {
    this.edgeMaterial = createSynapseEdgeMaterial(isDark);
    this.trace = new RetrievalTraceLayer(this.brainGroup, isDark);
    void assets.mount("knowledge-node", new THREE.Group(), (model) => {
      const mesh = model.getObjectByProperty("isMesh", true) as THREE.Mesh;
      this.sculpture = mesh.geometry;
      if (this.nodeMesh && !this.dense) {
        this.nodeMesh.geometry.dispose();
        this.nodeMesh.geometry = this.sculpture.clone();
        this.nodeMesh.boundingSphere = null;
      }
    });
  }

  theme(isDark: boolean, palette: Palette) {
    this.isDark = isDark;
    this.palette = palette;
    this.edgeMaterial.uniforms.uBaseOpacity!.value = isDark ? 0.34 : 0.28;
    this.edgeMaterial.uniforms.uGlowStrength!.value = isDark ? 1.35 : 0.95;
    this.edgeMaterial.blending = isDark ? THREE.AdditiveBlending : THREE.NormalBlending;
    this.edgeMaterial.needsUpdate = true;
    this.trace.theme(isDark);
    this.refresh();
  }

  tick(elapsed: number, intensity: number) {
    this.edgeMaterial.uniforms.uTime!.value = elapsed;
    this.trace.tick(elapsed, intensity);
  }

  public updateGraph(
    points: Brain3DPoint[],
    edges: Brain3DEdgeInput[],
    growth: BrainGrowthMetrics,
    showSuperseded: boolean,
    dense: boolean,
  ): void {
    this.points = showSuperseded ? points : points.filter((p) => !p.superseded);
    this.dense = dense;
    this.pointIndex = new Map(this.points.map((p) => [p.id, p]));
    this.edges = edges.filter((e) => (showSuperseded || !e.superseded) && this.pointIndex.has(e.source) && this.pointIndex.has(e.target));
    this.growth = growth;
    this.showSuperseded = showSuperseded;
    this.refresh();
  }

  select(id: string | null) {
    this.selectedId = id;
    this.rebuildNodes();
    this.rebuildEdges();
  }

  fire(trace: FiringTrace | null) {
    this.firingTrace = trace;
    this.refresh();
  }

  private refresh() {
    this.rebuildNodes();
    this.rebuildEdges();
    this.trace.update(this.firingTrace, this.edges, this.pointIndex, this.palette);
  }

  private releaseNodeMesh(mesh: THREE.InstancedMesh): void {
    mesh.geometry.dispose();
    (mesh.material as THREE.Material).dispose();
    mesh.dispose();
  }

  private rebuildNodes(): void {
    const count = this.points.length;
    const usingBasic = this.nodeMesh?.material instanceof THREE.MeshBasicMaterial;
    if (this.nodeMesh && (this.nodeMesh.count !== count || this.dense !== usingBasic)) {
      this.brainGroup.remove(this.nodeMesh);
      this.releaseNodeMesh(this.nodeMesh);
      this.nodeMesh = null;
    }
    if (!count) return;

    if (!this.nodeMesh) {
      const dense = this.dense;
      const geometry = dense
        ? new THREE.IcosahedronGeometry(1, 0)
        : this.sculpture?.clone() ?? new THREE.SphereGeometry(1, 14, 14);
      const material = dense
        ? new THREE.MeshBasicMaterial()
        : new THREE.MeshStandardMaterial({ roughness: 0.25, metalness: 0.15 });
      this.nodeMesh = new THREE.InstancedMesh(geometry, material, count);
      this.nodeMesh.instanceMatrix.setUsage(THREE.DynamicDrawUsage);
      this.brainGroup.add(this.nodeMesh);
    }
    const mesh = this.nodeMesh;
    if (mesh.material instanceof THREE.MeshStandardMaterial) {
      mesh.material.emissive.copy(this.palette.key);
      mesh.material.emissiveIntensity = this.growth.luminosity * (this.isDark ? 0.55 : 0.2);
    }
    const highlight = computeOneHopHighlight(this.selectedId, this.edges);
    const firingNodes = new Set(this.firingTrace?.nodeIds ?? []);
    const matrix = new THREE.Matrix4();
    const color = new THREE.Color();
    const dimColor = this.palette.dim;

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
        color.lerp(this.palette.active, 0.55);
      } else if (point.superseded && this.showSuperseded) {
        color.lerp(this.palette.history, 0.72);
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
    const cA = new THREE.Color();
    const cB = new THREE.Color();

    let offset = 0;
    for (let i = 0; i < this.edges.length; i += 1) {
      const edge = this.edges[i]!;
      const src = this.pointIndex.get(edge.source)!;
      const dst = this.pointIndex.get(edge.target)!;

      const isFiring = firingEdgeKeys.has(`${edge.source}->${edge.target}`);
      const isFocused = Boolean(
        this.selectedId && (edge.source === this.selectedId || edge.target === this.selectedId),
      );
      const isDimmed = Boolean(
        this.selectedId && !(highlight.has(edge.source) && highlight.has(edge.target)),
      );

      if (isFiring) {
        cA.copy(this.palette.active);
        cB.copy(this.palette.rim);
      } else {
        cA.setHex(src.colorHex);
        cB.setHex(dst.colorHex);
      }
      const pulse = isFiring ? 1.0 : isFocused ? 0.72 : 0.0;
      const alpha = isFiring ? 1.0 : isFocused ? 0.95 : isDimmed ? 0.14 : (edge.superseded || src.superseded || dst.superseded ? 0.25 : 0.75);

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

  dispose() {
    if (this.nodeMesh) this.releaseNodeMesh(this.nodeMesh);
    if (this.edgeLines) this.edgeLines.geometry.dispose();
    this.edgeMaterial.dispose();
    this.trace.dispose();
  }
}
