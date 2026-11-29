import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useRunStream } from "./useRunStream";

class MockEventSource {
  static last: MockEventSource | null = null;
  url: string;
  onopen: (() => void) | null = null;
  onerror: (() => void) | null = null;
  onmessage: ((ev: MessageEvent) => void) | null = null;
  listeners = new Map<string, (ev: MessageEvent) => void>();
  closed = false;

  constructor(url: string) {
    this.url = url;
    MockEventSource.last = this;
  }

  addEventListener(name: string, fn: (ev: MessageEvent) => void) {
    this.listeners.set(name, fn);
  }

  removeEventListener(name: string) {
    this.listeners.delete(name);
  }

  close() {
    this.closed = true;
  }
}

describe("useRunStream", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    MockEventSource.last = null;
  });

  it("connects, parses JSON and non-JSON frames, and closes on unmount", () => {
    vi.stubGlobal("EventSource", MockEventSource);
    const { result, unmount } = renderHook(({ url }) => useRunStream(url), {
      initialProps: { url: null as string | null },
    });
    expect(result.current.connected).toBe(false);

    const { result: live, unmount: unmountLive } = renderHook(() => useRunStream("/api/stream"));
    const src = MockEventSource.last!;
    act(() => {
      src.onopen?.();
    });
    expect(live.current.connected).toBe(true);

    act(() => {
      src.onmessage?.({ data: '{"step":1}' } as MessageEvent);
      src.onmessage?.({} as MessageEvent);
      src.listeners.get("update")?.({ data: "[1,2]" } as MessageEvent);
      src.listeners.get("snapshot")?.({ data: "bad-json" } as MessageEvent);
      src.listeners.get("snapshot")?.({} as MessageEvent);
      src.onerror?.();
      src.listeners.get("run_failed")?.({ data: '{"ok":false}' } as MessageEvent);
      src.listeners.get("run_completed")?.({ data: '{"ok":true}' } as MessageEvent);
    });
    expect(live.current.latest).toEqual({ ok: true });
    expect(live.current.frames.length).toBeGreaterThanOrEqual(4);
    expect(live.current.connected).toBe(false);
    expect(src.closed).toBe(true);

    unmount();
    unmountLive();
    expect(src.closed).toBe(true);
  });
});
