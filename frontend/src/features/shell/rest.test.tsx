import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { queryClient } from "@/queryClient";
import { useConversationSession } from "@/features/brain/conversationSession";
import { hold } from "@/lib/held";
import { useKeptState } from "@/lib/keptState";
import { useAppStore } from "@/store/appStore";
import { CommandPaletteHost } from "@/features/command/CommandPaletteHost";
import { commandIsWaiting } from "@/features/command/waiting";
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
