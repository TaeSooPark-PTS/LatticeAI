import * as THREE from "three";
import { meshes, type SceneAssetLoader } from "./SceneAssetLoader";
import type { CommunityHull } from "./spatialLayout";
import { colorForCommunity } from "./brainGrowth";

export class CommunityLayer {
  readonly group = new THREE.Group();
  private fallback = new THREE.IcosahedronGeometry(1, 1);
  private prototype = new THREE.Group();
  private materials = new Set<THREE.MeshStandardMaterial>();
  private hulls: CommunityHull[] = [];
  private scale = 1;
  private requested = false;

  constructor(private assets: SceneAssetLoader) {}

  update(hulls: CommunityHull[], scale: number) {
    this.hulls = hulls;
    this.scale = scale;
    if (hulls.length && !this.requested) {
      this.requested = true;
      void this.assets.mount("community-shell", this.prototype, (model) => {
        this.prototype.add(model);
        this.draw();
      });
    }
    this.draw();
  }

  private draw() {
    this.group.clear();
    this.materials.forEach((material) => material.dispose());
    this.materials.clear();
    for (const hull of this.hulls) {
      const model = this.prototype.clone();
      const wireframe = !model.children.length;
      if (wireframe) model.add(new THREE.Mesh(this.fallback, []));
      const material = new THREE.MeshStandardMaterial({
        color: colorForCommunity(hull.index, ""),
        transparent: true, opacity: 0.16, depthWrite: false, wireframe,
      });
      this.materials.add(material);
      meshes(model, (mesh) => { mesh.material = material; });
      model.position.copy(hull.center).multiplyScalar(this.scale);
      model.scale.setScalar(hull.radius * this.scale);
      model.name = hull.id;
      this.group.add(model);
    }
  }

  dispose() {
    this.update([], 1);
    this.fallback.dispose();
  }
}
