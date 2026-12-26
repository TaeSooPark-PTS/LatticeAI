import { createHash } from "crypto";
import * as vscode from "vscode";
import type { LatticeAIClient } from "./client";

const SETTING = "ltcai.checkDocuments";
const HEARTBEAT_MS = 60_000;
const SETTLE_MS = 500;

export interface OpenDocument {
  file: string;
  revision: number;
  sha256: string;
  language: string;
  unsaved: boolean;
  trusted: boolean;
  folders: string[];
  places: string[];
}

function openPlaces(): string[] {
  return [
    vscode.window.activeTerminal && "terminal",
    vscode.window.activeNotebookEditor && "notebook",
    vscode.debug.activeDebugSession && "debugger",
  ].filter((place): place is string => Boolean(place));
}

export function describeDocument(document?: vscode.TextDocument): OpenDocument | undefined {
  if (!document) return undefined;
  return {
    file: document.uri.toString(),
    // WHY: the version of a file starts again when it is reopened or shown in a second window.
    revision: Date.now(),
    sha256: createHash("sha256").update(document.getText()).digest("hex"),
    language: document.languageId,
    unsaved: document.isDirty,
    trusted: vscode.workspace.isTrusted,
    folders: (vscode.workspace.workspaceFolders ?? []).map((folder) => folder.uri.toString()).slice(0, 100),
    places: openPlaces(),
  };
}

const isOn = () => vscode.workspace.getConfiguration("ltcai").inspect<boolean>("checkDocuments")?.globalValue === true;

export class DocumentReporter implements vscode.Disposable {
  private readonly watched: vscode.Disposable[] = [];
  private timer?: NodeJS.Timeout;
  private readonly heartbeat: NodeJS.Timeout;
  private reported = false;

  constructor(private readonly client: LatticeAIClient) {
    const soon = () => this.schedule();
    const now = () => void this.send();
    this.watched.push(
      vscode.window.onDidChangeActiveTextEditor(now),
      vscode.window.onDidChangeActiveNotebookEditor(now),
      vscode.window.onDidChangeActiveTerminal(now),
      vscode.window.onDidChangeWindowState(now),
      vscode.debug.onDidChangeActiveDebugSession(now),
      vscode.workspace.onDidGrantWorkspaceTrust(now),
      vscode.workspace.onDidChangeTextDocument((change) => {
        if (change.document === vscode.window.activeTextEditor?.document) soon();
      }),
      vscode.workspace.onDidChangeConfiguration((change) => {
        if (change.affectsConfiguration(SETTING)) now();
      }),
    );
    this.heartbeat = setInterval(now, HEARTBEAT_MS);
    now();
  }

  private schedule(): void {
    if (this.timer || !isOn()) return;
    this.timer = setTimeout(() => {
      this.timer = undefined;
      void this.send();
    }, SETTLE_MS);
  }

  async send(): Promise<void> {
    try {
      if (isOn()) {
        if (!vscode.window.state.focused) return;
        const document = describeDocument(vscode.window.activeTextEditor?.document);
        this.reported = true;
        await this.client.reportDocument(document ? { client: "vscode", document } : { client: "vscode" });
      } else if (this.reported) {
        this.reported = false;
        await this.client.reportDocument({ client: "vscode", on: false });
      }
    } catch (error) {
      console.warn("Lattice AI could not check the open file:", error);
    }
  }

  dispose(): void {
    clearInterval(this.heartbeat);
    clearTimeout(this.timer);
    this.watched.forEach((one) => one.dispose());
  }
}
