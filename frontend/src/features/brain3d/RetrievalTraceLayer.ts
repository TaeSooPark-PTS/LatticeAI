import * as THREE from "three";
import { createSparkMaterial } from "./brainShaders";
import type { Brain3DPoint, Brain3DEdgeInput, FiringTrace } from "./brainGrowth";
import type { Palette } from "./scenePalette";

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

export class RetrievalTraceLayer {
  private sparkPoints: THREE.Points | null = null;
  private sparkSlots: SparkSlot[] = [];
  private sparkMaterial: THREE.ShaderMaterial;
  private path = new THREE.LineSegments(new THREE.BufferGeometry(), new THREE.LineBasicMaterial({
    transparent: true, depthWrite: false, opacity: 0.85,
  }));

  constructor(private brainGroup: THREE.Group, dark: boolean) {
    this.sparkMaterial = createSparkMaterial(dark);
    this.path.visible = false;
    const retrieval = new THREE.Group();
    retrieval.add(this.path);
    this.brainGroup.add(retrieval);
  }

  theme(dark: boolean) {
    this.sparkMaterial.blending = dark ? THREE.AdditiveBlending : THREE.NormalBlending;
    this.sparkMaterial.uniforms.uSize!.value = dark ? 18 : 14;
  }

  update(firingTrace: FiringTrace | null, edges: Brain3DEdgeInput[], pointIndex: Map<string, Brain3DPoint>, palette: Palette) {
    this.clear();
    this.path.material.color.copy(palette.active);
    const vertices: number[] = [];
    const activeEdges = firingTrace?.edges.length
      ? firingTrace.edges
      : edges.slice(0, Math.min(28, edges.length));

    for (let i = 0; i < activeEdges.length; i += 1) {
      const edge = activeEdges[i]!;
      const src = pointIndex.get(edge.source);
      const dst = pointIndex.get(edge.target);
      if (!src || !dst) continue;
      if (firingTrace?.edges.length) vertices.push(src.x, src.y, src.z, dst.x, dst.y, dst.z);
      this.sparkSlots.push({
        ax: src.x,
        ay: src.y,
        az: src.z,
        bx: dst.x,
        by: dst.y,
        bz: dst.z,
        phase: (i * 0.27) % 1,
        speed: firingTrace?.edges.length ? 0.65 : 0.22,
        color: firingTrace?.edges.length ? palette.active : palette.history,
      });
    }

    this.path.geometry = new THREE.BufferGeometry();
    this.path.geometry.setAttribute("position", new THREE.Float32BufferAttribute(vertices, 3));
    this.path.visible = vertices.length > 0;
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
      intensities[i] = firingTrace?.edges.length ? 1 : 0.55;
    }

    const geometry = new THREE.BufferGeometry();
    geometry.setAttribute("position", new THREE.BufferAttribute(positions, 3));
    geometry.setAttribute("color", new THREE.BufferAttribute(colors, 3));
    geometry.setAttribute("aIntensity", new THREE.BufferAttribute(intensities, 1));
    this.sparkPoints = new THREE.Points(geometry, this.sparkMaterial);
    this.sparkPoints.frustumCulled = false;
    this.brainGroup.add(this.sparkPoints);
  }

  tick(elapsed: number, intensity: number) {
    this.path.material.opacity = 0.75 + 0.2 * Math.sin(elapsed * 5);
    if (this.sparkPoints) {
      const posAttr = this.sparkPoints.geometry.getAttribute("position") as THREE.BufferAttribute;
      for (let i = 0; i < this.sparkSlots.length; i += 1) {
        const slot = this.sparkSlots[i]!;
        const t = (slot.phase + elapsed * slot.speed * intensity) % 1;
        posAttr.setXYZ(
          i,
          slot.ax + (slot.bx - slot.ax) * t,
          slot.ay + (slot.by - slot.ay) * t,
          slot.az + (slot.bz - slot.az) * t,
        );
      }
      posAttr.needsUpdate = true;
    }

  }

  private clear() {
    this.path.geometry.dispose();
    if (this.sparkPoints) {
      this.brainGroup.remove(this.sparkPoints);
      this.sparkPoints.geometry.dispose();
      this.sparkPoints = null;
    }
    this.sparkSlots = [];

  }

  dispose() {
    this.clear();
    this.path.material.dispose();
    this.sparkMaterial.dispose();
  }
}
