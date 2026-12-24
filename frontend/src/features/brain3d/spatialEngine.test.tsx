import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { Group, Mesh, MeshStandardMaterial } from "three";
import { gpu, resetGpu } from "@/test/threeHarness";
import { serveSculptures } from "@/test/gltfHarness";
import { SpatialQuality } from "../shell/useSpatialLayout";
import { SpatialObjectStage } from "./SpatialObjectStage";
import { resetWebGLSupportCacheForTest } from "./webglSupport";
import { SceneAssetLoader, meshes } from "./SceneAssetLoader";
import { spatialLayout } from "./spatialLayout";
import { colorForCommunity, computeBrainGrowth, extractFiringTrace } from "./brainGrowth";
import { useAppStore } from "@/store/appStore";

vi.mock("three", async (importOriginal) => (await import("@/test/threeHarness")).mockThree(await importOriginal()));

beforeEach(() => {
  resetGpu();
  resetWebGLSupportCacheForTest();
  useAppStore.setState({ theme: "dark" });
});

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("maps Rust positions, string memberships and explicit indices while dropping invalid hulls", () => {
  const center = { x: 1, y: 2, z: -1 };
  const hull = { community_id: "c", radius: 0.6, center };
  const snapshot_id = "s1";
  const growth = computeBrainGrowth(3, 0);
  const node = { id: "a", label: "A", type: "Concept" };
  const { snapshot, points, hulls } = spatialLayout([
    { ...node, raw: { position3d: center, superseded: true, community_id: "c" } },
    { ...node, id: "b", community_index: 3 },
    { ...node, id: "c", raw: { position3d: { x: Infinity } } },
  ], growth, { data: { snapshot_id, community_hulls: [
    { ...hull, community_index: 2 }, null, { ...hull, center: {} },
    { ...hull, radius: NaN }, { ...hull, radius: 0 },
  ] } });
  expect(snapshot).toBe(snapshot_id);
  expect(hulls).toEqual([{ id: "c", radius: 0.6, center, index: 2 }]);
  expect(points[0]).toMatchObject({ x: growth.scale, z: -growth.scale, superseded: true, colorHex: colorForCommunity(2, "") });
  expect(points[1]!.colorHex).toEqual(colorForCommunity(3, ""));
  expect(points[2]).toEqual(spatialLayout([{ ...node, id: "c" }], growth).points[0]);
  expect(extractFiringTrace({ snapshot_id, retrieval_edges: [{ from: "b", to: "c" }] })).toMatchObject({
    snapshotId: "s1", edges: [{ source: "b", target: "c" }],
  });
});

it("brings the wide layout of the app into the reach of the camera", () => {
  const growth = computeBrainGrowth(2, 0);
  const node = { label: "A", type: "Concept" };
  const { points, hulls } = spatialLayout([
    { ...node, id: "a", raw: { position3d: { x: 0, y: -1200, z: 0 } } },
    { ...node, id: "b", raw: { position3d: { x: 600, y: 0, z: 300 } } },
  ], growth, { community_hulls: [{ community_id: "c", radius: 100, center: { x: 300, y: 0, z: 0 } }] });
  expect(points.map(({ x, y, z }) => [x, y, z].map((value) => value / growth.scale))).toEqual([
    [0, expect.closeTo(-2.4, 3), 0], [expect.closeTo(1.2, 3), 0, expect.closeTo(0.6, 3)],
  ]);
  expect(hulls[0]).toMatchObject({ radius: expect.closeTo(0.2), center: { x: expect.closeTo(0.6) } });
});

it("shares a parse, retries HTTP errors, and ignores completions after disposal", async () => {
  const assets = new SceneAssetLoader();
  const host = new Group();
  const ready = vi.fn();
  vi.stubGlobal("fetch", async () => ({ ok: false }));
  await assets.mount("source-capsule", host, ready);
  expect(ready).not.toHaveBeenCalled();
  const requests = serveSculptures();
  for (const name of ["source-capsule", "source-capsule", "chronicle-strata", "synapse-beacon"] as const) {
    await assets.mount(name, host, ready);
  }
  expect(requests).toHaveBeenCalledTimes(3);
  expect(ready).toHaveBeenCalledTimes(4);
  const pending = assets.mount("brain-core", host, ready);
  const cached = assets.mount("source-capsule", host, ready);
  assets.dispose();
  await Promise.all([pending, cached]);
  expect(ready).toHaveBeenCalledTimes(4);
});

const stage = <SpatialObjectStage asset="memory-prism" label="Memory" />;

it("uses accessible or supplied HTML when reduced or unsupported", () => {
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  const view = render(stage);
  expect(screen.getByRole("img")).toHaveAccessibleName("Memory");
  view.rerender(<SpatialQuality.Provider value="reduced">{stage}</SpatialQuality.Provider>);
  vi.spyOn(window, "matchMedia").mockReturnValue({ matches: true } as MediaQueryList);
  view.rerender(<SpatialObjectStage asset="brain-core" label="Brain" fallback={<p>Static</p>} />);
  expect(screen.getByText("Static")).toBeTruthy();
  expect(gpu.renderers).toHaveLength(0);
});

it("renders a real prism, accepts pointer and keyboard rotation and releases the viewport on context loss", async () => {
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({} as never);
  serveSculptures();
  const view = render(stage);
  const host = await screen.findByRole("group");
  const canvas = host.querySelector("canvas")!;
  const model = gpu.lastScene!.children.find((item) => item instanceof Group) as Group;
  const materials = new Set<MeshStandardMaterial>();
  await waitFor(() => {
    meshes(model.children[0] as Group, (mesh: Mesh) => materials.add(mesh.material as MeshStandardMaterial));
    expect(materials.size).toBeGreaterThan(2);
  });
  host.setPointerCapture = vi.fn();
  host.hasPointerCapture = vi.fn().mockReturnValueOnce(false).mockReturnValue(true);
  fireEvent.pointerDown(host);
  fireEvent.pointerMove(host);
  fireEvent.pointerMove(host, { movementX: 8 });
  fireEvent.keyDown(host, { key: "ArrowRight" });
  await waitFor(() => expect(model.rotation.y).toBeGreaterThan(0));
  act(() => useAppStore.getState().setTheme("light"));
  view.rerender(<SpatialObjectStage asset="memory-prism" label="Memory" active />);
  expect([...materials].some((material) => material.emissiveIntensity === 0.48)).toBe(true);
  fireEvent(canvas, new Event("webglcontextlost"));
  expect(screen.getByRole("img")).toBeTruthy();
  expect(gpu.renderers[0]!.disposed).toBe(true);
});

it("caps high resolution, disables dense antialiasing and recovers from renderer failure", async () => {
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({} as never);
  vi.stubGlobal("devicePixelRatio", 3);
  serveSculptures();
  const view = render(<SpatialQuality.Provider value="high">{stage}</SpatialQuality.Provider>);
  await screen.findByRole("group");
  expect(gpu.renderers[0]!.pixelRatio).toBe(2);
  view.rerender(<SpatialQuality.Provider value="dense">{stage}</SpatialQuality.Provider>);
  expect(gpu.renderers.at(-1)!.parameters.antialias).toBe(false);
  gpu.failRenderer = true;
  view.rerender(stage);
  expect(await screen.findByRole("img")).toBeTruthy();
});
