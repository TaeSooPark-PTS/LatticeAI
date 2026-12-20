import { act, fireEvent, render, renderHook, screen } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { useSpatialLayout } from "./useSpatialLayout";
import { SpatialRail } from "./SpatialRail";
import { ContextToolbar } from "./ContextToolbar";
import { InspectorDrawer } from "./InspectorDrawer";

it("remembers rail and quality across mounts and tolerates blocked storage", () => {
  const first = renderHook(useSpatialLayout);
  expect(first.result.current.collapsed).toBe(true);
  act(() => {
    first.result.current.toggleRail();
    first.result.current.setQuality("high");
  });
  const next = renderHook(useSpatialLayout);
  expect(next.result.current).toMatchObject({ collapsed: false, quality: "high" });
  act(() => next.result.current.toggleRail());
  expect(localStorage.getItem("lattice.rail")).toBe("collapsed");
  vi.stubGlobal("localStorage", null);
  try {
    expect(renderHook(useSpatialLayout).result.current.quality).toBe("balanced");
  } finally {
    vi.unstubAllGlobals();
  }
});

it("exposes seven destinations and names the expanded rail control", () => {
  const toggle = vi.fn();
  render(<SpatialRail active="library" collapsed={false} onToggle={toggle} />);
  expect(screen.getAllByRole("link")).toHaveLength(7);
  const utility = screen.getByRole("navigation", { name: /관리 화면 이동|Management/i });
  expect(Array.from(utility.querySelectorAll("a"), link => link.hash)).toEqual(["#/review", "#/models", "#/settings"]);
  expect(screen.getByRole("link", { current: "page" })).toHaveAttribute("href", "#/models");
  fireEvent.click(screen.getByRole("button"));
  expect(toggle).toHaveBeenCalledOnce();
});

it("wraps enabled tools and returns inspector focus to its opener", () => {
  render(<ContextToolbar label="Tools"><button>A</button><button disabled>B</button><button>C</button></ContextToolbar>);
  const first = screen.getByText("A");
  first.focus();
  fireEvent.keyDown(first, { key: "ArrowLeft" });
  expect(screen.getByText("C")).toHaveFocus();
  fireEvent.keyDown(screen.getByText("C"), { key: "ArrowRight" });
  fireEvent.keyDown(first, { key: "Tab" });
  fireEvent.keyDown(screen.getByRole("toolbar"), { key: "ArrowLeft" });
  expect(first).toHaveFocus();
  const close = vi.fn();
  const drawer = render(<InspectorDrawer title="Node" onClose={close}>Details</InspectorDrawer>);
  fireEvent.keyDown(document.activeElement!, { key: "Tab" });
  fireEvent.keyDown(document.activeElement!, { key: "Escape" });
  expect(close).toHaveBeenCalledOnce();
  drawer.unmount();
  expect(first).toHaveFocus();
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("tabindex", "0");
  document.body.appendChild(svg);
  svg.focus();
  const panel = render(<InspectorDrawer title="Node" onClose={close}>Details</InspectorDrawer>);
  panel.unmount();
  svg.remove();
});
