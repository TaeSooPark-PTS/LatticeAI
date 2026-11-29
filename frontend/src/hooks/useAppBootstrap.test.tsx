import { renderHook, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { useAppStore } from "@/store/appStore";
import { useAppBootstrap } from "./useAppBootstrap";

describe("useAppBootstrap", () => {
  it("extracts ?node= deep-link parameter from hash route", async () => {
    useAppStore.setState({ focusedGraphNodeId: null });
    window.location.hash = "#/knowledge-graph?node=doc:8f-a_b";
    renderHook(() => useAppBootstrap());
    await waitFor(() => expect(useAppStore.getState().focusedGraphNodeId).toBe("doc:8f-a_b"));
    window.location.hash = "";
  });
});
