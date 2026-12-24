import { useEffect, useRef } from "react";
import * as THREE from "three";
import "@/i18n/spatial";
import { t } from "@/i18n";
import { useAppStore } from "@/store/appStore";
import { FrameLoop } from "@/lib/frameLoop";
import type { Quality } from "../shell/useSpatialLayout";
import { SceneAssetLoader } from "./SceneAssetLoader";
import { StudioEnvironment } from "./StudioEnvironment";
import { VolumetricCoreLayer } from "./VolumetricCoreLayer";
import { scenePalette } from "./scenePalette";
import type { ObjectProps } from "./SpatialObjectStage";

type Props = ObjectProps & { quality: Quality; onFailure: (failed: boolean) => void };

export default function ObjectViewport({ asset, label, active = false, quality, onFailure }: Props) {
  const theme = useAppStore((state) => state.theme);
  const paletteRevision = useAppStore((state) => state.paletteRevision);
  const language = useAppStore((state) => state.language);
  const host = useRef<HTMLDivElement>(null);
  const angle = useRef(0);
  const current = useRef<{ studio: StudioEnvironment; object: VolumetricCoreLayer } | null>(null);

  useEffect(() => {
    const container = host.current!;
    let renderer: THREE.WebGLRenderer;
    try {
      renderer = new THREE.WebGLRenderer({ alpha: true, antialias: quality !== "dense" });
    } catch {
      onFailure(true);
      return;
    }
    const canvas = renderer.domElement;
    const scene = new THREE.Scene();
    const camera = new THREE.PerspectiveCamera(42, 1, 0.1, 30);
    const assets = new SceneAssetLoader();
    const palette = scenePalette();
    const studio = new StudioEnvironment(scene, renderer, palette, theme === "dark");
    const object = new VolumetricCoreLayer(assets, asset, palette, active);
    current.current = { studio, object };
    scene.add(object.group);
    container.appendChild(canvas);
    renderer.setPixelRatio(Math.min(window.devicePixelRatio, quality === "high" ? 2 : 1));
    function resize() {
      const width = Math.max(1, container.clientWidth);
      const height = Math.max(1, container.clientHeight);
      camera.aspect = width / height;
      camera.position.z = 3.4 / Math.min(camera.aspect, 1);
      camera.updateProjectionMatrix();
      renderer.setSize(width, height);
    }
    resize();
    const observer = new ResizeObserver(resize);
    observer.observe(container);
    const lost = () => onFailure(true);
    canvas.addEventListener("webglcontextlost", lost);
    function draw() {
      object.group.rotation.y += (angle.current - object.group.rotation.y) * 0.16;
      renderer.render(scene, camera);
    }
    draw();
    const loop = new FrameLoop(draw, Infinity, true);
    return () => {
      current.current = null;
      loop.stop();
      observer.disconnect();
      canvas.removeEventListener("webglcontextlost", lost);
      object.dispose();
      assets.dispose();
      studio.dispose();
      renderer.dispose();
      renderer.forceContextLoss();
      canvas.remove();
    };
  }, [asset, quality, onFailure]);

  useEffect(() => {
    const palette = scenePalette();
    current.current?.studio.theme(palette, theme === "dark");
    current.current?.object.theme(palette, active);
  }, [theme, paletteRevision, active]);

  return (
    <div
      className="spatial-object"
      ref={host}
      tabIndex={0}
      role="group"
      aria-label={`${label} · ${t(language, "spatial.rotate")}`}
      onPointerDown={(event) => event.currentTarget.setPointerCapture(event.pointerId)}
      onPointerMove={(event) => {
        if (event.currentTarget.hasPointerCapture(event.pointerId)) angle.current += event.movementX * 0.015;
      }}
      onKeyDown={(event) => {
        angle.current += (Number(event.key === "ArrowRight") - Number(event.key === "ArrowLeft")) * Math.PI / 8;
      }}
    />
  );
}
