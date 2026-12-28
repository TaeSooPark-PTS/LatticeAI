import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { queryClient } from "@/queryClient";
import { useConversationSession } from "@/features/brain/conversationSession";
import { hold } from "@/lib/held";
import { useKeptState } from "@/lib/keptState";
import { useAppStore } from "@/store/appStore";
import { CommandPaletteHost } from "@/features/command/CommandPaletteHost";
import { commandIsWaiting } from "@/features/command/waiting";
import * as scroll from "@/lib/pageScroll";
import { startRest } from "./rest";

const nothing = { messages: [], conversationId: null, preferLocalOnly: false, draft: "", imageData: null };
const ask = () => window.latticeRest!.ask();
const page = () => {
  const answer = ask();
  if (answer.hold) throw new Error("the page wants to stay");
  return answer.page;
};

function wakeWith(id: string, given: ReturnType<typeof page> | null, command = false) {
  window.__LATTICE_RESUME__ = { id, page: given && JSON.parse(JSON.stringify(given)), command };
  startRest();
}

function Section() {
  const [section, setSection] = useKeptState<"general" | "layout">("test.section", "general");
  return <button type="button" onClick={() => setSection("layout")}>{section}</button>;
}

beforeEach(() => {
  localStorage.setItem("lattice.productFlow.complete", "true");
  sessionStorage.clear();
  window.location.hash = "#/brain";
  useConversationSession.setState(nothing);
  startRest();
});

afterEach(() => {
  delete window.latticeRest;
  delete window.__LATTICE_RESUME__;
});

describe("what keeps the page", () => {
  it("lets a quiet page go and stays before the first setup is done", () => {
    expect(ask().hold).toBe(false);
    localStorage.clear();
    expect(ask().hold).toBe(true);
  });

  it("stays while work runs and goes once it ends", async () => {
    const first = hold();
    const second = hold();
    first();
    first();
    expect(ask().hold).toBe(true);
    second();
    expect(ask().hold).toBe(false);

    let finish = () => {};
    const work = queryClient.getMutationCache().build(queryClient, {
      mutationFn: () => new Promise<void>((resolve) => { finish = resolve; }),
    }).execute(undefined);
    await vi.waitFor(() => expect(ask().hold).toBe(true));
    finish();
    await work;
    expect(ask().hold).toBe(false);
  });

  it("stays for typed input that it cannot bring back", () => {
    const view = render(<><input aria-label="name" defaultValue="old" /><textarea aria-label="chat" data-kept /></>);
    const name = screen.getByLabelText("name");
    fireEvent.input(screen.getByLabelText("chat"), { target: { value: "hello" } });
    expect(ask().hold).toBe(false);
    fireEvent.focusIn(name);
    fireEvent.input(name, { target: { value: "new" } });
    expect(ask().hold).toBe(true);
    fireEvent.input(name, { target: { value: "old" } });
    expect(ask().hold).toBe(false);
    fireEvent.input(name, { target: { value: "new" } });
    view.unmount();
    expect(ask().hold).toBe(false);
  });

  it("ignores unmounted fields while preserving edits on a reattached form", () => {
    const field = document.createElement("textarea");
    field.value = "saved";
    document.body.append(field);
    expect(ask().hold).toBe(false);
    fireEvent.input(field, { target: { value: "edit" } });
    expect(ask().hold).toBe(true);
    field.remove();
    expect(ask().hold).toBe(false);
    document.body.append(field);
    expect(ask().hold).toBe(true);
    field.remove();
    expect(window.latticeRest!.go(null, false)).toBe(true);
  });

  it("keeps an edited selection after refocus and ignores other controls", () => {
    const view = render(<><button type="button">open</button><select aria-label="color"><option>blue</option></select></>);
    fireEvent.focusIn(screen.getByRole("button"));
    fireEvent.change(screen.getByRole("button"));
    const select = screen.getByRole("combobox");
    fireEvent.change(select);
    fireEvent.focusIn(select);
    expect(ask().hold).toBe(true);
    view.unmount();
    expect(ask().hold).toBe(false);
  });

  it("stays for a changed choice and for an open dialog", () => {
    const view = render(<><input type="checkbox" aria-label="agree" /><div role="dialog" data-kept /></>);
    expect(ask().hold).toBe(false);
    fireEvent.click(screen.getByLabelText("agree"));
    expect(ask().hold).toBe(true);
    view.rerender(<div role="dialog" />);
    expect(ask().hold).toBe(true);
  });
});

describe("what comes back", () => {
  it("restores scroll during layout and stops on input or expiry", () => {
    const scroller = document.createElement("div");
    Object.defineProperties(scroller, { scrollHeight: { value: 800 }, clientHeight: { value: 100 } });
    const lookup = vi.spyOn(scroll, "pageScroller").mockReturnValue(scroller);
    const frames: FrameRequestCallback[] = [];
    const raf = vi.spyOn(window, "requestAnimationFrame").mockImplementation(next => frames.push(next));
    const clock = vi.spyOn(performance, "now").mockReturnValue(20);
    try {
      scroller.scrollTop = 680;
      const saved = page();
      expect(saved.scroll).toBe("bottom");
      scroller.scrollTop = 0;
      wakeWith("first", saved);
      frames.shift()!(0);
      expect(scroller.scrollTop).toBe(700);
      window.dispatchEvent(new Event("wheel"));
      scroller.scrollTop = 25;
      frames.shift()!(0);
      expect(scroller.scrollTop).toBe(25);
      wakeWith("second", { ...saved, scroll: 300 });
      frames.shift()!(0);
      expect(scroller.scrollTop).toBe(300);
      wakeWith("third", { ...saved, scroll: 301 });
      clock.mockReturnValue(6000);
      frames.shift()!(0);
      expect(scroller.scrollTop).toBe(300);
      expect(frames).toHaveLength(0);
    } finally {
      clock.mockRestore();
      raf.mockRestore();
      lookup.mockRestore();
    }
  });

  it("brings back the talk, the draft and the picture once", () => {
    const talk = {
      messages: [{ role: "user" as const, content: "hi" }, { role: "assistant" as const, content: "hello" }],
      conversationId: "brain-1", preferLocalOnly: true, draft: "half a sentence", imageData: "data:image/png;base64,AA==",
    };
    useConversationSession.setState(talk);
    const given = page();
    expect(given.route).toBe("/brain");
    useConversationSession.setState(nothing);
    wakeWith("1", given);
    expect(useConversationSession.getState()).toMatchObject(talk);

    useConversationSession.setState(nothing);
    wakeWith("1", given);
    expect(useConversationSession.getState().draft).toBe("");
  });

  it("keeps the talk of one workspace out of another", () => {
    useConversationSession.setState({ draft: "secret" });
    const given = page();
    useConversationSession.setState(nothing);
    wakeWith("2", { ...given, workspaceId: "another" });
    expect(useConversationSession.getState().draft).toBe("");
    expect(useAppStore.getState().workspaceId).not.toBe("another");
  });

  it("brings back a chosen section on the same screen only", () => {
    const view = render(<Section />);
    fireEvent.click(screen.getByRole("button"));
    const given = page();
    view.unmount();
    wakeWith("3", { ...given, route: "/settings" });
    expect(render(<Section />).container.textContent).toBe("general");
    wakeWith("4", given);
    expect(render(<Section />).container.textContent).toBe("layout");
    act(() => void window.dispatchEvent(new Event("hashchange")));
    expect(render(<Section />).container.textContent).toBe("general");
  });

  it("opens the command palette that the shortcut asked for", async () => {
    wakeWith("5", null, true);
    expect(commandIsWaiting()).toBe(true);
    render(<CommandPaletteHost language="en" />);
    expect(commandIsWaiting()).toBe(false);
  });

  it("goes to a link without loading the page again", () => {
    useConversationSession.setState({ draft: "still here" });
    const opened = vi.fn();
    window.addEventListener("lattice:open-command", opened, { once: true });
    expect(window.latticeRest!.go("/capture", true)).toBe(true);
    expect(window.location.hash).toBe("#/capture");
    expect(opened).toHaveBeenCalledOnce();
    expect(useConversationSession.getState().draft).toBe("still here");
  });
});
