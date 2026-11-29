import { randomUUID } from "node:crypto";
import * as vscode from "vscode";
import { escapeHtml, nonce } from "./webviewSecurity";
import { client } from "./extensionState";

const _diffDocs = new Map<string, string>();

export class DiffContentProvider implements vscode.TextDocumentContentProvider {
  provideTextDocumentContent(uri: vscode.Uri): string {
    return _diffDocs.get(uri.toString()) ?? "";
  }
}

export function stripCodeFences(text: string): string {
  return text.trim()
    .replace(/^```[a-zA-Z0-9_-]*\n?/, "")
    .replace(/\n?```$/, "");
}

export async function streamIntoEditor(
  message: string,
  editor: vscode.TextEditor,
  selection: vscode.Selection
) {
  let accumulated = "";
  await vscode.window.withProgress(
    { location: vscode.ProgressLocation.Notification, title: "Lattice AI: Editing..." },
    async () => {
      for await (const chunk of client.streamGenerate(message)) {
        accumulated += chunk;
      }
    }
  );

  const cleaned = accumulated.trim()
    .replace(/^```[a-z]*\n?/, "")
    .replace(/\n?```$/, "");

  await editor.edit((eb) => eb.replace(selection, cleaned));
}

export async function diffEditSelection(
  message: string,
  editor: vscode.TextEditor,
  selection: vscode.Selection
) {
  let accumulated = "";
  await vscode.window.withProgress(
    { location: vscode.ProgressLocation.Notification, title: "Lattice AI: Generating edit..." },
    async () => {
      for await (const chunk of client.streamGenerate(message)) {
        accumulated += chunk;
      }
    }
  );

  const cleaned = accumulated.trim()
    .replace(/^```[a-z]*\n?/, "")
    .replace(/\n?```$/, "");

  const originalUri = editor.document.uri;
  const lang = editor.document.languageId;
  const selectedText = editor.document.getText(selection);

  const proposedUri = originalUri.with({ scheme: "ltcai-diff", path: originalUri.path + ".proposed" });
  const originalFull = editor.document.getText();
  const proposedFull = originalFull.slice(0, editor.document.offsetAt(selection.start))
    + cleaned
    + originalFull.slice(editor.document.offsetAt(selection.end));

  _diffDocs.set(proposedUri.toString(), proposedFull);

  await vscode.commands.executeCommand(
    "vscode.diff",
    originalUri,
    proposedUri,
    `Lattice AI Edit — ${originalUri.path.split("/").pop()}`
  );

  const choice = await vscode.window.showInformationMessage(
    "Apply this edit?",
    { modal: false },
    "Apply",
    "Discard"
  );
  _diffDocs.delete(proposedUri.toString());

  if (choice === "Apply") {
    await editor.edit((eb) => eb.replace(selection, cleaned));
    await vscode.commands.executeCommand("workbench.action.closeActiveEditor");
  }
}

export async function showTextDiff(uri: vscode.Uri, before: string, after: string, name: string): Promise<void> {
  const id = randomUUID();
  const original = uri.with({ scheme: "ltcai-diff", path: uri.path + ".before", query: id });
  const proposed = uri.with({ scheme: "ltcai-diff", path: uri.path + ".proposed", query: id });
  _diffDocs.set(original.toString(), before);
  _diffDocs.set(proposed.toString(), after);
  try {
    await Promise.all([vscode.workspace.openTextDocument(original), vscode.workspace.openTextDocument(proposed)]);
    await vscode.commands.executeCommand("vscode.diff", original, proposed, `Lattice AI Proposal — ${name}`);
  } finally {
    _diffDocs.delete(original.toString());
    _diffDocs.delete(proposed.toString());
  }
}

export function renderGardenHTML(tree: any): string {
  const styleNonce = nonce();
  const folders: any[] = Array.isArray(tree?.folders) ? tree.folders : Object.entries(tree?.structure ?? {})
    .map(([name, info]) => ({ name, ...(info as Record<string, unknown>) }));
  const rows = folders.filter(Boolean).map((folder) => {
    const recent = Array.isArray(folder.files)
      ? folder.files.slice(-3).map((file: any) => file?.name)
      : Array.isArray(folder.recent) ? folder.recent.slice(0, 3) : [];
    return `<tr><td><b>${escapeHtml(folder.name)}</b></td><td>${escapeHtml(folder.description)}</td>
      <td>${escapeHtml(folder.count)} files</td><td>${recent.map(escapeHtml).join("<br>")}</td></tr>`;
  }).join("");

  return `<!DOCTYPE html><html lang="en"><head><meta charset="utf-8">
    <meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'nonce-${styleNonce}'; base-uri 'none'; form-action 'none'">
    <style nonce="${styleNonce}">
      body { font-family: var(--vscode-font-family); padding: 16px; }
      table { border-collapse: collapse; width: 100%; }
      th, td { border: 1px solid var(--vscode-panel-border); padding: 6px; text-align: left; }
    </style><title>Knowledge Garden</title></head><body>
    <h2>Knowledge Garden</h2><p><code>${escapeHtml(tree?.root ?? tree?.brain_dir)}</code></p>
    <table><thead><tr><th>Folder</th><th>Purpose</th><th>Files</th><th>Recent</th></tr></thead>
    <tbody>${rows}</tbody></table></body></html>`;
}
