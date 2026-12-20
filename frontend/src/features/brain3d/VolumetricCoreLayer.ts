import * as THREE from "three";
import { meshes, SceneAssetLoader, type AssetName } from "./SceneAssetLoader";
import type { Palette } from "./scenePalette";

export class VolumetricCoreLayer {
  readonly group = new THREE.Group();
  private model = new THREE.Group();
  private fallback = new THREE.Mesh(new THREE.IcosahedronGeometry(0.8, 1), new THREE.MeshStandardMaterial());
  private glow = new THREE.Mesh(new THREE.PlaneGeometry(3.6, 3.6), new THREE.ShaderMaterial({
    uniforms: { tint: { value: new THREE.Color() } },
    transparent: true,
    depthWrite: false,
    blending: THREE.AdditiveBlending,
    vertexShader: `
      varying vec2 vUv;
      void main() {
        vUv = uv;
        vec4 center = modelViewMatrix[3];
        center.xy += position.xy * length(modelViewMatrix[0].xyz);
        gl_Position = projectionMatrix * center;
      }
    `,
    fragmentShader: `
      varying vec2 vUv;
      uniform vec3 tint;
      void main() {
        vec2 p = vUv * 2.0 - 1.0;
        float density = max(0.0, 1.0 - dot(p, p));
        gl_FragColor = vec4(tint, 0.24 * pow(density, 3.5));
      }
    `,
  }));

  constructor(assets: SceneAssetLoader, name: AssetName, private palette: Palette, private active = false) {
    this.model.add(this.fallback);
    this.group.add(this.model, this.glow);
    this.theme(palette, active);
    void assets.mount(name, this.model, (model) => {
      this.model.add(model);
      this.theme(this.palette, this.active);
    });
  }

  theme(palette: Palette, active = this.active) {
    this.palette = palette;
    this.active = active;
    const tint = active ? palette.active : palette.key;
    this.glow.material.uniforms.tint!.value.copy(tint);
    meshes(this.model, ({ material }) => {
      material.emissive.copy(tint);
      material.emissiveIntensity = active ? 0.48 : 0.09;
    });
  }

  dispose() {
    this.fallback.geometry.dispose();
    this.fallback.material.dispose();
    this.glow.geometry.dispose();
    this.glow.material.dispose();
    this.group.clear();
  }
}
