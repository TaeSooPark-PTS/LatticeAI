import * as React from "react";
import type { CanvasBoards } from "@/api/canvas";
import { isRecord } from "@/lib/utils";
import { parseBoard, type Board } from "./board";

export const PUSH_DELAY_MS = 2_000;

export type SyncState = "off" | "synced" | "waiting" | "failed" | "conflict";
type Mark = { version: number; changed: boolean };

export const markKey = (key: string) => `${key}.sync`;
export const asideKey = (key: string) => `${key}.aside`;

function readMark(key: string): Mark | null {
  try {
    const mark: unknown = JSON.parse(localStorage.getItem(markKey(key)) ?? "null");
    return isRecord(mark) && Number.isSafeInteger(mark.version) ? { version: Number(mark.version), changed: mark.changed === true } : null;
  } catch {
    return null;
  }
}

function keep(key: string, text: string) {
  try {
    localStorage.setItem(key, text);
  } catch {
    return;
  }
}

function forget(key: string) {
  try {
    localStorage.removeItem(key);
  } catch {
    return;
  }
}

export function useBoardSync({ boards, storage, name, board, damaged, revision, adopt }: {
  boards: CanvasBoards | undefined;
  storage: string;
  name: string;
  board: Board;
  damaged: boolean;
  revision: number;
  adopt: (board: Board, text: string) => boolean;
}) {
  const [state, setState] = React.useState<SyncState>(boards ? "waiting" : "off");
  const live = React.useRef({ board, adopt, name });
  live.current = { board, adopt, name };
  const mark = React.useRef<Mark>({ version: 0, changed: false });
  const settled = React.useRef(false);
  const alive = React.useRef(0);
  const sending = React.useRef(false);
  const unstored = React.useRef(damaged);

  const known = React.useCallback(() => (unstored.current ? null : readMark(storage)), [storage]);
  const note = React.useCallback((next: Mark) => {
    mark.current = next;
    if (!unstored.current) keep(markKey(storage), JSON.stringify(next));
  }, [storage]);
  const stored = React.useCallback((ok: boolean) => {
    unstored.current = !ok;
    if (!boards) return;
    if (ok) note(mark.current);
    else forget(markKey(storage));
  }, [boards, note, storage]);

  const push = React.useCallback(async () => {
    if (!boards || !settled.current || sending.current) return;
    const visit = alive.current;
    sending.current = true;
    setState("waiting");
    try {
      while (mark.current.changed) {
        const content = live.current.board.serialize();
        const answer = await boards.save({ name: live.current.name, base_version: mark.current.version, content });
        if (alive.current !== visit) return;
        if (answer === "conflict") {
          settled.current = false;
          setState("conflict");
          return;
        }
        note({ version: answer.version, changed: live.current.board.serialize() !== content });
      }
      setState("synced");
    } catch {
      if (alive.current === visit) setState("failed");
    } finally {
      if (alive.current === visit) sending.current = false;
    }
  }, [boards, note]);

  const take = React.useCallback((content: string, version: number) => {
    const next = parseBoard(content);
    if (!next) {
      setState("failed");
      return;
    }
    settled.current = true;
    mark.current = { version, changed: false };
    stored(live.current.adopt(next, content));
    setState("synced");
  }, [stored]);

  const meet = React.useCallback(async (choice: "ask" | "theirs" | "mine") => {
    const visit = alive.current;
    setState("waiting");
    try {
      const record = await boards!.load();
      if (alive.current !== visit) return;
      const mine = live.current.board;
      const text = mine.serialize();
      const last = known();
      const untouched = !mark.current.changed && (last ? !last.changed : !mine.cards.size);
      if (choice === "theirs") keep(asideKey(storage), text);
      if (record && record.content !== text && choice !== "mine" && (untouched || choice === "theirs" || record.version !== last?.version)) {
        if (choice === "theirs" || untouched) take(record.content, record.version);
        else setState("conflict");
        return;
      }
      settled.current = true;
      note({ version: record?.version ?? 0, changed: (record?.content ?? "") !== text && (!!record || mine.cards.size > 0) });
      await push();
    } catch {
      if (alive.current === visit) setState("failed");
    }
  }, [boards, known, note, push, storage, take]);

  React.useEffect(() => {
    if (!boards) return undefined;
    void meet("ask");
    return () => {
      alive.current += 1;
      settled.current = false;
      sending.current = false;
    };
  }, [boards, meet]);

  React.useEffect(() => {
    if (!boards || !revision) return undefined;
    note({ version: settled.current ? mark.current.version : known()?.version ?? 0, changed: true });
    setState((now) => (now === "synced" ? "waiting" : now));
    const timer = window.setTimeout(() => void push(), PUSH_DELAY_MS);
    return () => window.clearTimeout(timer);
  }, [boards, known, note, push, revision]);

  return { state, resolve: meet, stored };
}
