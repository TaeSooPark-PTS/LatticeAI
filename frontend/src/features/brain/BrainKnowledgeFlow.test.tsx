import { fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import {
  BrainMemoryAutomation,
  ConversationKnowledgeTrace,
} from "./BrainKnowledgeFlow";
import type {
  BrainBrief,
  BrainProactiveAction,
  BrainProactiveActivity,
  IngestionState,
  KnowledgeGraphModel,
} from "./types";

function brief(overrides: Partial<BrainBrief> = {}): BrainBrief {
  return {
    status: "forming",
    score: 42,
    headlineKey: "brain.brief.headline.forming",
    bodyKey: "brain.brief.body.forming",
    focus: { kind: "memory", title: "", detail: "", source: "", score: 0, empty: true },
    nextActions: [],
    suggestedQuestions: [],
    proactiveActions: [],
    evidence: [],
    generatedAt: "",
    ...overrides,
  };
}

function ingestion(overrides: Partial<IngestionState> = {}): IngestionState {
  return {
    sourceType: "file",
    label: "보고서.pdf",
    stage: "parsing",
    startedAt: 0,
    completedAt: null,
    newMemories: 0,
    newEntities: 0,
    ...overrides,
  };
}

function node(id: string, overrides: Partial<KnowledgeGraphModel["nodes"][number]> = {}) {
  return { id, label: id, type: "Concept", summary: "", importance: 1, ...overrides };
}

function action(id: string, intent: BrainProactiveAction["intent"]): BrainProactiveAction {
  return {
    id,
    intent,
    labelKey: "brain.flow.path.memory",
    detailKey: "brain.flow.path.input",
    prompt: "해줘",
    route: "/app/brain",
    priority: 1,
    context: {},
  };
}

function activity(id: string, status: BrainProactiveActivity["status"]): BrainProactiveActivity {
  return {
    id,
    actionId: id,
    labelKey: "brain.automation.intent.ask",
    intent: "ask",
    status,
    startedAt: 0,
  };
}

describe("BrainMemoryAutomation", () => {
  it("grounds the full panel in focus, evidence, actions and activity", () => {
    const onAction = vi.fn();
    render(
      <BrainMemoryAutomation
        language="ko"
        brief={brief({
          focus: { kind: "memory", title: "예산 계획", detail: "", source: "메모", score: 1, empty: false },
          proactiveActions: [action("a1", "delegate"), action("a2", "review"), action("a3", "route"), action("a4", "ask")],
          evidence: [
            { id: "ev0", labelKey: "brain.flow.path.memory", value: 0, detailKey: "brain.flow.path.input" },
            { id: "ev1", labelKey: "brain.flow.path.memory", value: 3, detailKey: "brain.flow.path.input" },
            { id: "ev2", labelKey: "brain.flow.path.connections", value: 2, detailKey: "brain.flow.path.input" },
            { id: "ev3", labelKey: "brain.flow.path.automation", value: 1, detailKey: "brain.flow.path.input" },
            { id: "ev4", labelKey: "brain.flow.path.memory", value: 9, detailKey: "brain.flow.path.input" },
          ],
        })}
        activities={[
          activity("run1", "running"),
          activity("run2", "completed"),
          activity("run3", "failed"),
          activity("run4", "completed"),
        ]}
        streaming={false}
        onAction={onAction}
      />,
    );

    expect(screen.getByText("예산 계획")).toBeTruthy();
    expect(screen.getByText("메모")).toBeTruthy();
    const evidence = document.querySelectorAll(".brain-automation-evidence span");
    expect(evidence.length).toBe(3);
    expect(screen.getByText("Agent 실행")).toBeTruthy();
    expect(screen.getByText("검토함에 초안")).toBeTruthy();
    expect(screen.getByText("그래프에서 확인")).toBeTruthy();
    expect(screen.queryByText("기억으로 질문", { selector: "em" })).toBeNull();
    const rows = document.querySelectorAll(".brain-automation-activity li");
    expect(rows.length).toBe(3);
    expect(rows[0]!.getAttribute("data-status")).toBe("running");
    expect(screen.getByText("진행 중")).toBeTruthy();
    expect(screen.getByText("실패")).toBeTruthy();

    fireEvent.click(document.querySelectorAll(".brain-automation-actions button")[0]!);
    expect(onAction).toHaveBeenCalledWith(expect.objectContaining({ id: "a1" }));
  });

  it("admits when there is nothing grounded to automate yet", () => {
    render(
      <BrainMemoryAutomation
        language="ko"
        brief={brief()}
        activities={[]}
        streaming
        onAction={() => {}}
      />,
    );
    expect(
      screen.getByText("기억이 더 생기면 Brain이 근거가 있는 자동화를 이곳에 제안합니다."),
    ).toBeTruthy();
    expect(document.querySelector(".brain-automation-actions")).toBeNull();
    expect(document.querySelector(".brain-automation-activity")).toBeNull();
    expect(document.querySelector(".brain-automation-evidence")).toBeNull();
    expect(document.querySelector(".brain-automation-grounding em")).toBeNull();
  });

  it("compact: runs the primary action and opens the rest in the popover", async () => {
    const onAction = vi.fn();
    render(
      <BrainMemoryAutomation
        language="ko"
        compact
        brief={brief({
          focus: { kind: "memory", title: "예산 계획", detail: "", source: "메모", score: 1, empty: false },
          proactiveActions: [action("p1", "ask"), action("p2", "delegate"), action("p3", "review")],
        })}
        activities={[activity("run1", "completed")]}
        streaming={false}
        onAction={onAction}
      />,
    );
    const section = screen.getByTestId("brain-automation-dock");
    expect(section.className).toContain("has-more-actions");

    fireEvent.click(document.querySelector(".brain-automation-primary-action")!);
    expect(onAction).toHaveBeenCalledWith(expect.objectContaining({ id: "p1" }));

    const details = screen.getByTestId("brain-automation-more") as HTMLDetailsElement;
    await userEvent.click(details.querySelector("summary")!);
    expect(details.open).toBe(true);
    expect(document.querySelectorAll(".brain-automation-more-popover .brain-automation-actions button").length).toBe(3);
    expect(document.querySelector(".brain-automation-more-popover .brain-automation-activity")).toBeTruthy();

    fireEvent.click(
      document.querySelectorAll(".brain-automation-more-popover .brain-automation-actions button")[1]!,
    );
    expect(onAction).toHaveBeenCalledWith(expect.objectContaining({ id: "p2" }));

    fireEvent.keyDown(details, { key: "a" });
    expect(details.open).toBe(true);
    fireEvent.keyDown(details, { key: "Escape" });
    expect(details.open).toBe(false);
    expect(document.activeElement).toBe(details.querySelector("summary"));

    await userEvent.click(details.querySelector("summary")!);
    expect(details.open).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "기억 기반 행동 닫기" }));
    expect(details.open).toBe(false);
  });

  it("compact: a single action needs no popover and an empty brief says so", () => {
    const { rerender } = render(
      <BrainMemoryAutomation
        language="ko"
        compact
        brief={brief({ proactiveActions: [action("only", "route")] })}
        activities={[]}
        streaming
        onAction={() => {}}
      />,
    );
    const section = screen.getByTestId("brain-automation-dock");
    expect(section.className).toContain("has-single-action");
    expect(screen.queryByTestId("brain-automation-more")).toBeNull();
    expect((document.querySelector(".brain-automation-primary-action") as HTMLButtonElement).disabled).toBe(true);

    rerender(
      <BrainMemoryAutomation
        language="ko"
        compact
        brief={brief()}
        activities={[]}
        streaming={false}
        onAction={() => {}}
      />,
    );
    expect(screen.getByTestId("brain-automation-dock").className).toContain("has-no-actions");
    expect(
      screen.getByText("기억이 더 생기면 Brain이 근거가 있는 자동화를 이곳에 제안합니다."),
    ).toBeTruthy();
  });

  it("compact: hides the activity trail inside the popover when there is none", async () => {
    render(
      <BrainMemoryAutomation
        language="ko"
        compact
        brief={brief({ proactiveActions: [action("p1", "ask"), action("p2", "ask")] })}
        activities={[]}
        streaming={false}
        onAction={() => {}}
      />,
    );
    const details = screen.getByTestId("brain-automation-more") as HTMLDetailsElement;
    await userEvent.click(details.querySelector("summary")!);
    expect(document.querySelector(".brain-automation-more-popover")).toBeTruthy();
    expect(document.querySelector(".brain-automation-more-popover .brain-automation-activity")).toBeNull();
  });
});

describe("ConversationKnowledgeTrace", () => {
  it("walks the conversation into concepts while ingesting", () => {
    const onExploreBrain = vi.fn();
    render(
      <ConversationKnowledgeTrace
        language="ko"
        state={ingestion({ sourceType: "chat", stage: "embedding" })}
        concepts={[node("예산"), node("일정"), node("보고"), node("네번째")]}
        relationshipCount={7}
        onExploreBrain={onExploreBrain}
      />,
    );
    const trace = document.querySelector(".brain-conversation-trace")!;
    expect(trace.className).toContain("is-active");
    expect(screen.getByText("무슨 내용인지 파악하는 중")).toBeTruthy();
    expect(screen.getByText("예산 · 일정 · 보고")).toBeTruthy();
    expect(screen.getByText("실제 관계 7개")).toBeTruthy();
    fireEvent.click(screen.getByRole("button"));
    expect(onExploreBrain).toHaveBeenCalled();
  });

  it("rests once the conversation is stored and shows the empty graph hint", () => {
    const { rerender } = render(
      <ConversationKnowledgeTrace
        language="ko"
        state={null}
        concepts={[]}
        relationshipCount={0}
        onExploreBrain={() => {}}
      />,
    );
    expect(document.querySelector(".brain-conversation-trace")!.className).not.toContain("is-active");
    expect(screen.getByText("대화를 Brain 기억으로 보관")).toBeTruthy();
    expect(screen.getByText("첫 연결을 만드는 중")).toBeTruthy();

    rerender(
      <ConversationKnowledgeTrace
        language="ko"
        state={ingestion({ sourceType: "chat", stage: "complete" })}
        concepts={[]}
        relationshipCount={0}
        onExploreBrain={() => {}}
      />,
    );
    expect(document.querySelector(".brain-conversation-trace")!.className).not.toContain("is-active");
    expect(screen.getByText("내 지식으로 들어왔습니다")).toBeTruthy();
  });
});
