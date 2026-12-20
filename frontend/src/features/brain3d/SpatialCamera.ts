import { Vector3, type PerspectiveCamera } from "three";

const presets = {
  overview: [0.35, 0.22, 8.4],
  community: [0.8, 0.48, 6],
  focus: [0.15, 0.1, 5.2],
  retrieval: [-0.7, 0.34, 6.6],
  timeline: [1.55, 0.04, 8],
  topology: [0, 1.48, 9],
} as const;

export type CameraPreset = keyof typeof presets;
type Target = { x: number; y: number; z: number };

export class SpatialCamera {
  private angles = new Vector3(...presets.overview);
  private desired = this.angles.clone();
  private center = new Vector3();
  private target = new Vector3();
  private revolving = true;

  constructor(private camera: PerspectiveCamera, private reduced: boolean, private duration: number) {}

  preset(name: CameraPreset, point: Target = new Vector3(), ambient = false) {
    this.revolving = name === "overview";
    this.desired.fromArray(presets[name]);
    if (ambient) this.desired.z = 9.6;
    this.target.copy(point);
    if (this.reduced) this.update(0, 0);
  }

  snapshot() {
    return { angles: this.angles.toArray(), center: this.center.toArray() };
  }

  restore(view: { angles: number[]; center: number[] }) {
    this.revolving = false;
    this.desired.fromArray(view.angles);
    this.target.fromArray(view.center);
    this.update(0, 0);
  }

  cancel() {
    this.revolving = false;
    this.desired.copy(this.angles);
    this.target.copy(this.center);
  }

  drag(dx: number, dy: number) {
    this.desired.x -= dx * 0.007;
    this.desired.y = Math.max(-1.15, Math.min(1.15, this.desired.y + dy * 0.006));
  }

  zoom(delta: number) {
    this.desired.z = Math.max(3.2, Math.min(18, this.desired.z + delta * 0.005));
  }

  update(dt: number, speed: number) {
    if (this.revolving && !this.reduced) this.desired.x += dt * speed;
    const damp = this.reduced ? 1 : 1 - Math.exp(-3000 * dt / this.duration);
    this.angles.lerp(this.desired, damp);
    this.center.lerp(this.target, damp);
    const { x, y, z } = this.angles;
    this.camera.position.setFromSphericalCoords(z, Math.PI / 2 - y, x).add(this.center);
    this.camera.lookAt(this.center);
  }
}
