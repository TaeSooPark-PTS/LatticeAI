import * as THREE from "three";
import { RoomEnvironment } from "three/examples/jsm/environments/RoomEnvironment.js";
import type { Palette } from "./scenePalette";

export class StudioEnvironment {
  private key = new THREE.DirectionalLight();
  private rim = new THREE.DirectionalLight();
  private fill = new THREE.AmbientLight();
  readonly software: boolean;
  private reflectionTimer?: number;
  private target?: THREE.WebGLRenderTarget;

  constructor(private scene: THREE.Scene, private renderer: THREE.WebGLRenderer, palette: Palette, dark: boolean) {
    this.key.position.set(6, 5, 7);
    this.rim.position.set(-6, 2, -5);
    scene.add(this.key, this.rim, this.fill);
    renderer.toneMapping = THREE.ACESFilmicToneMapping;
    this.theme(palette, dark);
    const gl = renderer.getContext();
    const debug = gl.getExtension("WEBGL_debug_renderer_info");
    const device = gl.getParameter(debug ? debug.UNMASKED_RENDERER_WEBGL : gl.RENDERER);
    this.software = /swiftshader|llvmpipe|softpipe|software rasterizer/i.test(device);
    if (!this.software) this.reflectionTimer = window.setTimeout(() => this.buildReflections(), 0);
  }

  private buildReflections() {
    const generator = new THREE.PMREMGenerator(this.renderer);
    const room = new RoomEnvironment();
    try {
      this.target = generator.fromScene(room, 0.04, 0.1, 100, { size: 64 });
      this.scene.environment = this.target.texture;
    } catch {
      this.scene.environment = null;
    } finally {
      room.dispose();
      generator.dispose();
    }
  }

  theme(palette: Palette, dark: boolean) {
    this.renderer.toneMappingExposure = dark ? 1.18 : 1;
    this.key.color.copy(palette.key);
    this.key.intensity = dark ? 2.2 : 1.3;
    this.rim.color.copy(palette.rim);
    this.rim.intensity = dark ? 2 : 1;
    this.fill.color.copy(palette.fill);
    this.fill.intensity = dark ? 0.95 : 1.15;
  }

  dispose() {
    window.clearTimeout(this.reflectionTimer);
    this.scene.environment = null;
    this.target?.dispose();
    this.scene.remove(this.key, this.rim, this.fill);
    this.key.dispose();
    this.rim.dispose();
    this.fill.dispose();
  }
}
