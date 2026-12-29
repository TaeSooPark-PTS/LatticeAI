import { queryClient } from "@/queryClient";
import { readProductFlowComplete } from "@/components/productFlowState";
import { setCommandWaiting } from "@/features/command/waiting";
import { useConversationSession } from "@/features/brain/conversationSession";
import { isHeld } from "@/lib/held";
import { keptStates, returnKeptStates } from "@/lib/keptState";
import { pageScroller } from "@/lib/pageScroll";
import { useAppStore } from "@/store/appStore";

const KEPT = "[data-kept]";
const DIALOG = '[role="dialog"], [role="alertdialog"], dialog[open]';
const WOKEN = "lattice.woken";
const SETTLE_MS = 5_000;
const BOTTOM_PX = 64;

type Field = HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement;

type Page = {
  route: string;
  workspaceId: string | null;
  conversation: Pick<ReturnType<typeof useConversationSession.getState>, "messages" | "conversationId" | "preferLocalOnly" | "draft" | "imageData">;
  graph: Pick<ReturnType<typeof useAppStore.getState>, "focusedGraphNodeId" | "activeFiringTrace">;
  states: Record<string, string | null>;
  scroll: number | "bottom";
};

type Resume = { id: string; page: Page | null; command: boolean };

declare global {
  interface Window {
    latticeRest?: {
      ask: () => { hold: true } | { hold: false; page: Page };
      go: (route: string | null, command: boolean) => boolean;
    };
    __LATTICE_RESUME__?: Resume;
  }
}

const before = new WeakMap<EventTarget, string>();
const touched = new WeakSet<Field>();

const isField = (target: EventTarget | null): target is Field =>
  target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement || target instanceof HTMLSelectElement;

function changed(field: Field): boolean {
  if (!touched.has(field)) return false;
  if (field instanceof HTMLSelectElement || ["checkbox", "radio", "range", "color"].includes(field.type)) return true;
  return field.value !== (before.get(field) ?? "");
}

function unfinished(): boolean {
  const fields = document.querySelectorAll<Field>("input, textarea, select");
  for (const field of fields) if (changed(field)) return true;
  return [...document.querySelectorAll(DIALOG)].some((dialog) => !dialog.closest(KEPT));
}

function scrolled(): Page["scroll"] {
  const { scrollTop, scrollHeight, clientHeight } = pageScroller();
  return scrollHeight > clientHeight && scrollHeight - clientHeight - scrollTop <= BOTTOM_PX ? "bottom" : scrollTop;
}

function ask(): ReturnType<NonNullable<Window["latticeRest"]>["ask"]> {
  if (!readProductFlowComplete() || isHeld() || queryClient.isMutating() > 0 || unfinished()) return { hold: true };
  const { messages, conversationId, preferLocalOnly, draft, imageData } = useConversationSession.getState();
  const { workspaceId, focusedGraphNodeId, activeFiringTrace } = useAppStore.getState();
  return {
    hold: false,
    page: {
      route: window.location.hash.replace(/^#/, ""),
      workspaceId,
      conversation: { messages, conversationId, preferLocalOnly, draft, imageData },
      graph: { focusedGraphNodeId, activeFiringTrace },
      states: keptStates(),
      scroll: scrolled(),
    },
  };
}

const openCommand = () => window.dispatchEvent(new Event("lattice:open-command"));

function go(route: string | null, command: boolean): boolean {
  if (route) window.location.hash = route;
  if (command) openCommand();
  return true;
}

function scrollBack(place: Page["scroll"]) {
  if (!place) return;
  const leaving = new AbortController();
  const until = performance.now() + SETTLE_MS;
  const stop = () => leaving.abort();
  for (const event of ["wheel", "pointerdown", "keydown", "hashchange"]) {
    window.addEventListener(event, stop, { signal: leaving.signal, passive: true });
  }
  const settle = () => {
    if (leaving.signal.aborted) return;
    const scroller = pageScroller();
    const most = scroller.scrollHeight - scroller.clientHeight;
    const target = place === "bottom" ? most : Math.min(place, most);
    if (Math.abs(scroller.scrollTop - target) > 1) scroller.scrollTop = target;
    if (scroller.scrollTop !== place && performance.now() < until) window.requestAnimationFrame(settle);
    else stop();
  };
  window.requestAnimationFrame(settle);
}

function wake() {
  const resume = window.__LATTICE_RESUME__;
  delete window.__LATTICE_RESUME__;
  if (!resume || sessionStorage.getItem(WOKEN) === resume.id) return;
  sessionStorage.setItem(WOKEN, resume.id);
  setCommandWaiting(resume.command);
  const { page } = resume;
  if (!page || page.workspaceId !== useAppStore.getState().workspaceId) return;
  useConversationSession.setState(page.conversation);
  useAppStore.setState(page.graph);
  if (window.location.hash.replace(/^#/, "") !== page.route) return;
  returnKeptStates(page.states);
  scrollBack(page.scroll);
}

export function startRest() {
  document.addEventListener("focusin", ({ target }) => {
    if (isField(target) && !touched.has(target)) before.set(target, target.value);
  }, true);
  for (const event of ["input", "change"]) {
    document.addEventListener(event, ({ target }) => {
      if (isField(target) && !target.closest(KEPT)) touched.add(target);
    }, true);
  }
  window.latticeRest = { ask, go };
  wake();
}
