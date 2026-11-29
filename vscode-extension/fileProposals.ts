import * as vscode from "vscode";
import { randomUUID } from "node:crypto";

export interface FileProposal {
  id: string;
  uri: vscode.Uri;
  filename: string;
  before: string;
  after: string;
}

export class FileProposals implements vscode.Disposable {
  private readonly drafts = new Map<string, FileProposal>();
  private readonly applying = new Set<string>();
  private readonly changes = new vscode.EventEmitter<void>();
  readonly onDidChange = this.changes.event;

  list(): FileProposal[] {
    return [...this.drafts.values()];
  }

  stage(uri: vscode.Uri, filename: string, before: string, after: string): void {
    for (const draft of this.drafts.values()) {
      if (draft.uri.toString() !== uri.toString()) continue;
      if (this.applying.has(draft.id)) throw new Error("A proposal for this file is being applied.");
      this.drafts.delete(draft.id);
    }
    const id = randomUUID();
    this.drafts.set(id, { id, uri, filename, before, after });
    this.changes.fire();
  }

  async decide(id: string, approved: boolean): Promise<void> {
    const draft = this.drafts.get(id);
    if (!draft || this.applying.has(id)) return;
    if (!approved) {
      this.drafts.delete(id);
      this.changes.fire();
      return;
    }
    this.applying.add(id);
    try {
      if ((await vscode.workspace.fs.stat(draft.uri)).type !== vscode.FileType.File) {
        throw new Error("The proposal target is no longer a regular file.");
      }
      const document = await vscode.workspace.openTextDocument(draft.uri);
      if (document.getText() !== draft.before || this.drafts.get(id) !== draft) {
        throw new Error("The file or proposal changed. Generate a new proposal.");
      }
      const edit = new vscode.WorkspaceEdit();
      edit.replace(draft.uri, new vscode.Range(document.positionAt(0), document.positionAt(draft.before.length)), draft.after);
      if (!await vscode.workspace.applyEdit(edit)) throw new Error("Could not apply the proposed edit.");
      this.drafts.delete(id);
      this.changes.fire();
      await vscode.window.showTextDocument(document);
    } finally {
      this.applying.delete(id);
    }
  }

  dispose(): void {
    this.changes.dispose();
    this.drafts.clear();
  }
}

export async function readExistingFile(uri: vscode.Uri): Promise<string | undefined> {
  try {
    const stat = await vscode.workspace.fs.stat(uri);
    if (stat.type !== vscode.FileType.File) throw new Error("Choose a regular file.");
  } catch (error) {
    if (error instanceof vscode.FileSystemError && error.code === "FileNotFound") return undefined;
    throw error;
  }
  return (await vscode.workspace.openTextDocument(uri)).getText();
}

export async function createOrStageFile(
  proposals: FileProposals,
  uri: vscode.Uri,
  filename: string,
  before: string | undefined,
  content: string,
): Promise<void> {
  const current = before ?? await readExistingFile(uri);
  if (current !== undefined) {
    proposals.stage(uri, filename, current, content);
    vscode.window.showInformationMessage("Lattice AI: Review the overwrite in Proposals & Approvals.");
    return;
  }
  const edit = new vscode.WorkspaceEdit();
  edit.createFile(uri, { overwrite: false, ignoreIfExists: false, contents: Buffer.from(content) });
  if (!await vscode.workspace.applyEdit(edit)) throw new Error("File creation failed. Check whether the target already exists.");
  await vscode.window.showTextDocument(uri);
}
