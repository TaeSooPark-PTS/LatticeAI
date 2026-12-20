import * as THREE from "three";
import { createDustMaterial } from "./brainShaders";

export class DustLayer {
  points: THREE.Points | null = null;

  constructor(private scene: THREE.Scene) {}

  update(count: number, dark: boolean, color: THREE.Color) {
    this.dispose();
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
    this.points = new THREE.Points(geometry, createDustMaterial(dark, color));
    this.scene.add(this.points);
  }

  dispose() {
    if (this.points) {
      this.scene.remove(this.points);
      this.points.geometry.dispose();
      (this.points.material as THREE.Material).dispose();
      this.points = null;
    }
  }
}
