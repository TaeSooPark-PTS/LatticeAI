import * as THREE from "three";
import { GLTFLoader } from "three/examples/jsm/loaders/GLTFLoader.js";
import core from "@/assets/spatial/brain-core.glb?url";
import shell from "@/assets/spatial/community-shell.glb?url";
import node from "@/assets/spatial/knowledge-node.glb?url";
import prism from "@/assets/spatial/memory-prism.glb?url";
import beacon from "@/assets/spatial/synapse-beacon.glb?url";
import strata from "@/assets/spatial/chronicle-strata.glb?url";
import capsule from "@/assets/spatial/source-capsule.glb?url";

const urls = {
  "brain-core": core,
  "community-shell": shell,
  "knowledge-node": node,
  "memory-prism": prism,
  "synapse-beacon": beacon,
  "chronicle-strata": strata,
  "source-capsule": capsule,
};

export type AssetName = keyof typeof urls;
type Sculpt = THREE.Mesh<THREE.BufferGeometry, THREE.MeshStandardMaterial>;

export function meshes(group: THREE.Group, visit: (mesh: Sculpt) => void) {
  group.traverse((child) => {
    if (child instanceof THREE.Mesh) visit(child);
  });
}

export function release(group: THREE.Group) {
  const resources = new Set<THREE.BufferGeometry | THREE.Material>();
  meshes(group, ({ geometry, material }) => {
    resources.add(geometry);
    resources.add(material);
  });
  resources.forEach((resource) => resource.dispose());
}

export class SceneAssetLoader {
  private cache = new Map<AssetName, Promise<THREE.Group>>();
  private abort = new AbortController();

  private async load(name: AssetName) {
    const { signal } = this.abort;
    const response = await fetch(urls[name], { signal });
    if (!response.ok) throw new Error(response.statusText);
    const bytes = await response.arrayBuffer();
    await new Promise<void>((resolve) => window.setTimeout(resolve, 0));
    signal.throwIfAborted();
    const { scene } = await new GLTFLoader().parseAsync(bytes, "");
    return scene;
  }

  mount(name: AssetName, host: THREE.Group, ready: (model: THREE.Group) => void) {
    const pending = this.cache.get(name) ?? this.load(name);
    this.cache.set(name, pending);
    return pending.then((model) => {
      if (this.abort.signal.aborted) return;
      host.clear();
      ready(model.clone());
    }, () => {
      this.cache.delete(name);
    });
  }

  dispose() {
    this.abort.abort();
    this.cache.forEach((model) => void model.then(release, () => undefined));
    this.cache.clear();
  }
}
