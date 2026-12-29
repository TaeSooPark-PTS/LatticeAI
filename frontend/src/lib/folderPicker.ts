
import { latticeApi } from "@/api/client";

export type BrowserFileHandle = {
  kind: "file";
  name: string;
  getFile: () => Promise<File>;
};

export type BrowserDirectoryHandle = {
  kind: "directory";
  name: string;
  values?: () => AsyncIterable<BrowserFileHandle | BrowserDirectoryHandle>;
  entries?: () => AsyncIterable<[string, BrowserFileHandle | BrowserDirectoryHandle]>;
};

type BrowserDirectoryPickerWindow = Window & {
  showDirectoryPicker?: () => Promise<BrowserDirectoryHandle>;
};

export function hasDesktopFolderPicker() {
  const internals = window.__TAURI_INTERNALS__ as { invoke?: unknown } | undefined;
  const page = window.location;
  const desktopOrigin = page.protocol === "tauri:" || (
    page.protocol === "http:" && page.hostname === "127.0.0.1" && /^(482[5-9]|483[0-4])$/.test(page.port)
  );
  return typeof window.latticeDesktop?.selectFolder === "function"
    || typeof window.__TAURI__?.core?.invoke === "function"
    || (desktopOrigin && typeof internals?.invoke === "function");
}

export function isAbortError(error: unknown) {
  return error instanceof DOMException && error.name === "AbortError";
}

export function browserFolderNameFromFiles(files: File[]) {
  const firstPath = (files[0] as (File & { webkitRelativePath?: string }) | undefined)?.webkitRelativePath || "";
  return firstPath.split("/").filter(Boolean)[0] || "";
}

async function directoryEntries(handle: BrowserDirectoryHandle) {
  const entries: Array<BrowserFileHandle | BrowserDirectoryHandle> = [];
  if (typeof handle.values === "function") {
    for await (const entry of handle.values()) entries.push(entry);
    return entries;
  }
  if (typeof handle.entries === "function") {
    for await (const [, entry] of handle.entries()) entries.push(entry);
  }
  return entries;
}

export async function filesFromBrowserDirectory(handle: BrowserDirectoryHandle): Promise<File[]> {
  const files: File[] = [];
  for (const entry of await directoryEntries(handle)) {
    if (entry.kind === "file") {
      files.push(await entry.getFile());
      continue;
    }
    files.push(...await filesFromBrowserDirectory(entry));
  }
  return files;
}

export type FolderSelection =
  | { kind: "path"; path: string }
  | { kind: "files"; files: File[]; name: string }
  | { kind: "cancelled" }
  | { kind: "unavailable" };

export async function pickFolder(): Promise<FolderSelection> {
  try {
    if (hasDesktopFolderPicker()) {
      const selectedPath = await latticeApi.selectFolder();
      if (selectedPath) return { kind: "path", path: selectedPath };
    }
    const browserPicker = (window as BrowserDirectoryPickerWindow).showDirectoryPicker;
    if (typeof browserPicker === "function") {
      const handle = await browserPicker.call(window);
      return { kind: "files", files: await filesFromBrowserDirectory(handle), name: handle.name };
    }
    return { kind: "unavailable" };
  } catch (error) {
    if (isAbortError(error)) return { kind: "cancelled" };
    return { kind: "unavailable" };
  }
}
