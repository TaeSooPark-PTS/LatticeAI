import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi, type MockInstance } from "vitest";
import { useAppStore } from "@/store/appStore";
import * as api from "@/api/appearance";
import * as base from "@/api/base";
import { fail, ok } from "@/test/renderPage";
import { adoptAppearance, startAppearance, useAppearance } from "./appearance";
import { PALETTES } from "./palettes";
import { MAX_BUNDLE_BYTES, THEME_SCHEMA } from "./themeBundle";
import ThemeStudio from "./ThemeStudio";

const KEY = "lattice.themeBundle";
const root = document.documentElement;
const property = (name: string) => root.style.getPropertyValue(`--${name}`);
const upload = (content: string) =>
  userEvent.upload(screen.getByLabelText("Import theme"), new File([content], "x.json", { type: "application/json" }));

let stop = () => {};

let save: MockInstance<typeof api.saveAppearance>;

beforeEach(() => {
  save = vi.spyOn(api, "saveAppearance").mockResolvedValue(ok({}) as never);
  localStorage.clear();
  useAppStore.setState({ theme: "dark" });
  stop = startAppearance();
});

afterEach(() => {
  stop();
  act(() => useAppearance.getState().apply(null));
  vi.restoreAllMocks();
});

describe("appearance", () => {
  it("restores a saved bundle and follows the dark and light switch", () => {
    localStorage.setItem(KEY, JSON.stringify({ schema: THEME_SCHEMA, name: "x", modes: { dark: { fg: "1 2% 3%" } } }));
    stop();
    stop = startAppearance();
    expect(property("foreground")).toBe("1 2% 3%");
    useAppStore.getState().setTheme("light");
    expect(property("foreground")).toBe("");
    useAppStore.getState().setTheme("dark");
    expect(property("foreground")).toBe("1 2% 3%");
    useAppStore.getState().setMode("basic");
    expect(root.dataset.layout).toBe("standard");
  });

  it("ignores a stored bundle that was tampered with or cannot be read", () => {
    localStorage.setItem(KEY, JSON.stringify({ schema: THEME_SCHEMA, name: "x", modes: { dark: { fg: "url(x)" } } }));
    stop();
    stop = startAppearance();
    expect(useAppearance.getState().bundle).toBeNull();
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new Error("blocked");
    });
    stop();
    stop = startAppearance();
    expect(useAppearance.getState().bundle).toBeNull();
  });
});

describe("ThemeStudio", () => {
  it("applies a palette, keeps the layout and returns to the default", async () => {
    render(<ThemeStudio language="en" />);
    const revision = useAppStore.getState().paletteRevision;
    await userEvent.click(screen.getByLabelText("High contrast"));
    expect(property("bg")).toBe(PALETTES["high-contrast"].dark.bg);
    expect(useAppStore.getState().paletteRevision).toBe(revision + 1);
    await userEvent.click(screen.getByLabelText("Mirrored"));
    expect(root.dataset.layout).toBe("mirrored");
    await userEvent.click(screen.getByLabelText("Red-green color vision"));
    expect(root.dataset.layout).toBe("mirrored");
    await userEvent.click(screen.getByLabelText("Default"));
    expect(property("success")).toBe("");
    expect(root.dataset.layout).toBe("mirrored");
    await userEvent.click(screen.getByLabelText("Standard"));
    expect(useAppearance.getState().bundle).toBeNull();
    expect(localStorage.getItem(KEY)).toBeNull();
    await userEvent.click(screen.getByLabelText("High contrast"));
    await userEvent.click(screen.getByLabelText("Default"));
    expect(useAppearance.getState().bundle).toBeNull();
  });

  it("edits a color and warns about low contrast", () => {
    root.style.setProperty("--surface", "0 0% 0%");
    render(<ThemeStudio language="en" />);
    fireEvent.change(screen.getByLabelText("Text"), { target: { value: "#777777" } });
    expect(property("fg")).toBe("0 0% 46.67%");
    expect(screen.getByLabelText("Custom")).toHaveProperty("checked", true);
    expect(screen.getByText("Some colors fall below AA contrast (4.5:1).")).toBeTruthy();
    fireEvent.click(screen.getByLabelText("Custom"));
    fireEvent.click(screen.getByText("Reset to default"));
    expect(property("fg")).toBe("");
  });

  it("reports readable contrast for the high-contrast palette", async () => {
    render(<ThemeStudio language="en" />);
    await userEvent.click(screen.getByLabelText("High contrast"));
    expect(screen.getByText("Text contrast meets AA (4.5:1).")).toBeTruthy();
  });

  it("imports a file as data and shows its name as text", async () => {
    render(<ThemeStudio language="en" />);
    const name = "<img src=x onerror=alert(1)>";
    await upload(JSON.stringify({ schema: THEME_SCHEMA, name, modes: { dark: { fg: "1 2% 3%" } } }));
    await waitFor(() => expect(screen.getByLabelText(name)).toBeTruthy());
    expect(document.querySelector("img")).toBeNull();
    fireEvent.change(screen.getByLabelText("Import theme"), { target: { files: [] } });
    expect(property("fg")).toBe("1 2% 3%");
  });

  it("refuses a hostile or oversized file and keeps the current theme", async () => {
    render(<ThemeStudio language="en" />);
    await upload(JSON.stringify({ schema: THEME_SCHEMA, name: "x", modes: { dark: { fg: "0 0% 0%;} *{" } } }));
    expect((await screen.findByRole("alert")).textContent).toContain("fg");
    await upload(" ".repeat(MAX_BUNDLE_BYTES + 1));
    await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("larger than 16 KB"));
    expect(useAppearance.getState().bundle).toBeNull();
    expect(root.style).toHaveLength(0);
  });

  it("exports the current bundle as JSON", async () => {
    let blob: Blob | undefined;
    Object.assign(URL, { createObjectURL: (value: Blob) => ((blob = value), "blob:x"), revokeObjectURL: vi.fn() });
    const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
    render(<ThemeStudio language="en" />);
    await userEvent.click(screen.getByLabelText("Blue-yellow color vision"));
    await userEvent.click(screen.getByText("Export theme"));
    expect(click).toHaveBeenCalledOnce();
    expect(JSON.parse(await blob!.text()).modes).toEqual(PALETTES["blue-yellow"]);
  });

  it("says when the browser cannot keep the theme", async () => {
    render(<ThemeStudio language="en" />);
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("full");
    });
    await userEvent.click(screen.getByLabelText("Focus"));
    expect(screen.getByRole("alert").textContent).toContain("could not save");
    expect(root.dataset.layout).toBe("focus");
  });
});

describe("the appearance of a person", () => {
  const night = { schema: THEME_SCHEMA, name: "Night", modes: { dark: { bg: "0 0% 5%" } } } as const;
  const kept = (chosen: boolean, bundle: unknown) => vi.spyOn(api, "readAppearance").mockResolvedValue(ok({ chosen, bundle }) as never);
  const bundle = () => useAppearance.getState().bundle;

  it("follows them to another browser", async () => {
    kept(true, night);
    await act(() => adoptAppearance("same"));
    expect(bundle()).toEqual(night);
    expect(property("bg")).toBe("0 0% 5%");
    expect(localStorage.getItem(KEY)).toContain("Night");
    expect(save).not.toHaveBeenCalled();
    await act(() => adoptAppearance("same"));
    kept(true, null);
    await act(() => adoptAppearance("same"));
    expect(bundle()).toBeNull();
  });

  it("keeps what was chosen before there was a place for it, but not for somebody else", async () => {
    kept(false, null);
    await adoptAppearance("same");
    expect(save).not.toHaveBeenCalled();
    act(() => useAppearance.getState().apply(night));
    save.mockClear();
    await adoptAppearance("same");
    expect(save).toHaveBeenCalledWith(night);
    await act(() => adoptAppearance("other"));
    expect(bundle()).toBeNull();
  });

  it("ignores a refusal, a broken theme and an answer that comes too late", async () => {
    vi.spyOn(api, "readAppearance").mockResolvedValue(fail("no", { chosen: true, bundle: night }) as never);
    await adoptAppearance("same");
    kept(true, { ...night, script: "alert(1)" });
    await adoptAppearance("same");
    expect(bundle()).toBeNull();
    kept(true, night);
    const late = adoptAppearance("same");
    act(() => useAppearance.getState().apply(null));
    await late;
    expect(bundle()).toBeNull();
  });

  it("is asked for and saved at one address", async () => {
    save.mockRestore();
    const get = vi.spyOn(base, "get").mockResolvedValue(ok({}) as never);
    const put = vi.spyOn(base, "put").mockResolvedValue(ok({}) as never);
    await Promise.all([api.readAppearance(), api.saveAppearance(null)]);
    expect(get.mock.calls[0]![0]).toBe("/api/appearance");
    expect(put.mock.calls[0]!.slice(0, 2)).toEqual(["/api/appearance", { bundle: null }]);
  });
});
