import { afterEach, expect, it, vi } from "vitest";
import { scrollPage } from "./pageScroll";

afterEach(() => {
  Reflect.deleteProperty(document, "elementFromPoint");
  document.body.replaceChildren();
});

it("scrolls the nearest part around the middle that can move", () => {
  const outer = document.createElement("div");
  const inner = document.createElement("div");
  outer.append(inner);
  document.body.append(outer);
  const scrollBy = vi.fn();
  Object.assign(outer, { scrollBy });
  outer.style.overflowY = "scroll";
  Object.defineProperties(outer, { scrollHeight: { value: 900 }, clientHeight: { value: 100 } });
  Object.defineProperties(inner, { scrollHeight: { value: 900 }, clientHeight: { value: 100 } });
  document.elementFromPoint = () => inner;
  scrollPage("down");
  expect(scrollBy).toHaveBeenCalledWith({ top: window.innerHeight * 0.8, behavior: "smooth" });
});

it("scrolls the whole page when nothing there can move", () => {
  const scrollBy = vi.fn();
  Object.assign(document.documentElement, { scrollBy });
  document.elementFromPoint = () => document.body;
  scrollPage("up");
  expect(scrollBy).toHaveBeenCalledWith({ top: window.innerHeight * -0.8, behavior: "smooth" });
  Reflect.deleteProperty(document.documentElement, "scrollBy");
});
