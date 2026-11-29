import * as React from "react";

export type StreamFrame = {
  event: string;
  data: Record<string, unknown>;
};

export type RunStreamState = {
  connected: boolean;
  latest: Record<string, unknown> | null;
  frames: StreamFrame[];
  error: string | null;
};

const KNOWN_EVENTS = [
  "snapshot",
  "update",
  "role_started",
  "role_step",
  "blackboard_artifact",
  "conflict_detected",
  "conflict_resolved",
  "run_completed",
  "run_failed",
];

function safeParse(raw: string): Record<string, unknown> {
  try {
    const parsed = JSON.parse(raw) as unknown;
    return parsed && typeof parsed === "object" && !Array.isArray(parsed)
      ? (parsed as Record<string, unknown>)
      : { raw: parsed };
  } catch {
    return { raw };
  }
}

export function useRunStream(url: string | null): RunStreamState {
  const [state, setState] = React.useState<RunStreamState>({
    connected: false,
    latest: null,
    frames: [],
    error: null,
  });

  React.useEffect(() => {
    if (!url || typeof globalThis.EventSource === "undefined") {
      setState({ connected: false, latest: null, frames: [], error: null });
      return;
    }

    const source = new globalThis.EventSource(url);
    const pushFrame = (eventName: string, rawData: string) => {
      const parsed = safeParse(rawData);
      const finished = eventName === "run_completed" || eventName === "run_failed";
      if (finished) source.close();
      setState((prev) => ({
        connected: !finished,
        latest: parsed,
        frames: [...prev.frames.slice(-49), { event: eventName, data: parsed }],
        error: null,
      }));
    };

    source.onopen = () => {
      setState((prev) => ({ ...prev, connected: true, error: null }));
    };
    source.onerror = () => {
      setState((prev) => ({ ...prev, connected: false, error: "stream_error" }));
    };
    source.onmessage = (msg) => {
      pushFrame("message", String(msg.data ?? "{}"));
    };

    const listeners: Array<[string, (evt: MessageEvent) => void]> = KNOWN_EVENTS.map((name) => {
      const handler = (evt: MessageEvent) => pushFrame(name, String(evt.data ?? "{}"));
      source.addEventListener(name, handler as EventListener);
      return [name, handler];
    });

    return () => {
      for (const [name, handler] of listeners) {
        source.removeEventListener(name, handler as EventListener);
      }
      source.close();
    };
  }, [url]);

  return state;
}
