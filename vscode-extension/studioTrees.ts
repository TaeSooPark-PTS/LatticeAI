import * as vscode from "vscode";
import type { LatticeAIClient } from "./client";
import { fetchPendingApprovals, submitApproval, type PendingApprovalItem } from "./approvals";
import { lastArtifacts, onArtifactsChanged } from "./extensionState";
import type { FileProposal, FileProposals } from "./fileProposals";
import { showTextDiff } from "./editorActions";
import { parseProposals, type ArtifactCard, type ProposalSummary } from "./surface";

export function normalizeMemories(payload: unknown): { id: string; title: string; content: string; kind: string }[] {
  const raw = payload as { memories?: unknown } | null;
  const rows: unknown[] = Array.isArray(payload) ? payload : Array.isArray(raw?.memories) ? raw.memories : [];
  return rows.flatMap((entry) => {
    if (!entry || typeof entry !== "object") return [];
    const item = entry as Record<string, unknown>;
    if (typeof item.id !== "string" || typeof item.content !== "string" || !item.content.trim()) return [];
    const title = typeof item.title === "string" && item.title.trim() ? item.title.trim() : item.content.trim().split("\n")[0];
    return [{ id: item.id, title: title.slice(0, 90), content: item.content, kind: typeof item.kind === "string" ? item.kind : "" }];
  });
}

type ReviewTarget =
  | { kind: "serverProposal"; value: ProposalSummary }
  | { kind: "agentApproval"; value: PendingApprovalItem }
  | { kind: "fileProposal"; value: FileProposal };

class StudioItem extends vscode.TreeItem {
  constructor(label: string, readonly target?: ReviewTarget) {
    super(label);
    if (target) {
      this.contextValue = target.kind;
      this.id = `${target.kind}:${"runId" in target.value ? target.value.runId : target.value.id}`;
      this.command = { command: "ltcai.reviewDiff", title: "Inspect", arguments: [this] };
    }
  }
}

class StudioTree implements vscode.TreeDataProvider<StudioItem>, vscode.Disposable {
  private readonly changes = new vscode.EventEmitter<void>();
  readonly onDidChangeTreeData = this.changes.event;

  constructor(private readonly items: () => Promise<StudioItem[]>) {}

  getTreeItem(item: StudioItem): StudioItem { return item; }
  getChildren(item?: StudioItem): Promise<StudioItem[]> { return item ? Promise.resolve([]) : this.items(); }
  refresh(): void { this.changes.fire(); }
  dispose(): void { this.changes.dispose(); }
}

async function reviewItems(client: LatticeAIClient, drafts: FileProposals): Promise<StudioItem[]> {
  const [proposals, approvals] = await Promise.allSettled([client.listProposals(), fetchPendingApprovals(client)]);
  const rows = drafts.list().map((value) => new StudioItem(`Overwrite ${value.filename}`, { kind: "fileProposal", value }));
  if (proposals.status === "fulfilled") {
    for (const value of parseProposals(proposals.value)) {
      const item = new StudioItem(value.title, { kind: "serverProposal", value });
      item.description = value.path;
      rows.push(item);
    }
  } else rows.push(new StudioItem("Change proposals unavailable"));
  if (approvals.status === "fulfilled") {
    for (const value of approvals.value) {
      const item = new StudioItem(value.label, { kind: "agentApproval", value });
      item.description = value.description;
      rows.push(item);
    }
  } else rows.push(new StudioItem("Agent approvals unavailable"));
  return rows;
}

async function memoryItems(client: LatticeAIClient): Promise<StudioItem[]> {
  const artifacts = (lastArtifacts?.cards ?? []).map((card, index) => {
    const item = new StudioItem(card.filename);
    item.id = `artifact:${index}:${card.path}`;
    item.description = card.detail;
    item.iconPath = new vscode.ThemeIcon("file");
    item.command = { command: "ltcai.openArtifact", title: "Open Artifact", arguments: [card] };
    return item;
  });
  try {
    const memories = normalizeMemories(await client.listMemories());
    return [...artifacts, ...memories.map((memory) => {
      const item = new StudioItem(memory.title);
      item.id = `memory:${memory.id}`;
      item.description = memory.kind;
      item.iconPath = new vscode.ThemeIcon("book");
      item.command = { command: "ltcai.inspectMemory", title: "Inspect Memory", arguments: [memory.content] };
      return item;
    })];
  } catch {
    return [...artifacts, new StudioItem("Brain memories unavailable")];
  }
}

async function inspectText(content: string, language: string): Promise<void> {
  const doc = await vscode.workspace.openTextDocument({ content, language });
  await vscode.window.showTextDocument(doc, vscode.ViewColumn.Beside);
}

async function inspectReview(client: LatticeAIClient, target: ReviewTarget): Promise<void> {
  switch (target.kind) {
    case "agentApproval":
      await inspectText(target.value.planSummary, "markdown");
      break;
    case "fileProposal":
      await showTextDiff(target.value.uri, target.value.before, target.value.after, target.value.filename);
      break;
    case "serverProposal": {
      const proposal = await client.proposal(target.value.id);
      const diff = proposal?.payload?.diff;
      if (Array.isArray(diff) || typeof diff === "string") {
        await inspectText(Array.isArray(diff) ? diff.join("\n") : diff, "diff");
      } else {
        await inspectText(JSON.stringify(proposal?.payload ?? {}, null, 2), "json");
      }
      break;
    }
  }
}

export function registerStudioTrees(context: vscode.ExtensionContext, client: LatticeAIClient, drafts: FileProposals): void {
  const reviews = new StudioTree(() => reviewItems(client, drafts));
  const memories = new StudioTree(() => memoryItems(client));
  const refresh = () => { reviews.refresh(); memories.refresh(); };
  const run = async (action: () => Promise<void>) => {
    try {
      await action();
    } catch (error) {
      vscode.window.showErrorMessage(`Lattice AI: ${String(error)}`);
    }
  };
  const decide = (item: StudioItem | undefined, approved: boolean) => run(async () => {
    const target = item?.target;
    if (!target) return;
    try {
      const action = approved ? "Approve" : "Reject";
      const detail = target.kind === "agentApproval" ? target.value.calls.join("\n") : undefined;
      if (await vscode.window.showWarningMessage(`${action} “${item.label}”?`, { modal: true, detail }, action) !== action) return;
      if (target.kind === "agentApproval") await submitApproval(client, target.value, approved);
      else if (target.kind === "fileProposal") await drafts.decide(target.value.id, approved);
      else if (approved) await client.approveProposal(target.value.id);
      else await client.rejectProposal(target.value.id, "rejected from VS Code");
    } finally {
      refresh();
    }
  });

  context.subscriptions.push(
    reviews, memories, drafts.onDidChange(() => reviews.refresh()), onArtifactsChanged(() => memories.refresh()),
    vscode.window.registerTreeDataProvider("ltcai.proposals", reviews),
    vscode.window.registerTreeDataProvider("ltcai.memories", memories),
    vscode.commands.registerCommand("ltcai.refreshReview", refresh),
    vscode.commands.registerCommand("ltcai.reviewApprove", (item) => decide(item, true)),
    vscode.commands.registerCommand("ltcai.reviewReject", (item) => decide(item, false)),
    vscode.commands.registerCommand("ltcai.reviewDiff", (item?: StudioItem) => run(async () => {
      if (item?.target) await inspectReview(client, item.target);
    })),
    vscode.commands.registerCommand("ltcai.inspectMemory", (content: string) => run(() => inspectText(content, "markdown"))),
    vscode.commands.registerCommand("ltcai.openArtifact", (card: ArtifactCard) => run(async () => {
      const base = vscode.workspace.workspaceFolders?.[0]?.uri;
      if (!base || !card?.path || card.path.split(/[/\\]/).includes("..") || /^(?:[/\\]|[a-z]:)/i.test(card.path)) {
        throw new Error("The artifact has no path in this workspace.");
      }
      await vscode.window.showTextDocument(vscode.Uri.joinPath(base, card.path));
    })),
  );
}

export class BrainCodeActions implements vscode.CodeActionProvider {
  provideCodeActions(document: vscode.TextDocument, range: vscode.Range): vscode.CodeAction[] {
    if (range.isEmpty) return [];
    const action = new vscode.CodeAction("Lattice AI: Explain Selection", vscode.CodeActionKind.QuickFix);
    action.command = {
      command: "ltcai.explainSelection",
      title: action.title,
      arguments: [document.getText(range)],
    };
    return [action];
  }
}
