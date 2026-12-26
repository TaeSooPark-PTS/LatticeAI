import * as vscode from "vscode";
import { LatticeAIClient } from "./client";

export interface PendingApprovalItem extends vscode.QuickPickItem {
  runId: string;
  token: string;
  planSummary: string;
  calls: string[];
}

export function plannedCalls(steps: unknown): string[] {
  if (!Array.isArray(steps)) return [];
  return steps.flatMap((step) => {
    if (typeof step?.action !== "string" || !step.action) return [];
    const args = step.args && typeof step.args === "object" ? Object.entries(step.args) : [];
    const shown = args.map(([name, value]) =>
      name === "content" ? `${name}=…` : `${name}=${typeof value === "string" ? value : JSON.stringify(value)}`);
    return [[step.action, ...shown].join(" ")];
  });
}

async function agreesToCalls(item: PendingApprovalItem): Promise<boolean> {
  const approve = "Approve";
  const detail = item.calls.length ? item.calls.join("\n") : "The plan names no step.";
  return await vscode.window.showWarningMessage(item.planSummary, { modal: true, detail }, approve) === approve;
}

export async function fetchPendingApprovals(c: LatticeAIClient): Promise<PendingApprovalItem[]> {
  const payload = await c.listApprovals();
  const items = Array.isArray(payload?.pending)
    ? payload.pending
    : Array.isArray(payload)
      ? payload
      : [];
  const seen = new Set<string>();
  return items
    .map((entry: any): PendingApprovalItem | null => {
      const runId = typeof entry?.run_id === "string" ? entry.run_id.trim()
        : typeof entry?.id === "string" ? entry.id.trim() : "";
      if (!runId || seen.has(runId)) return null;
      seen.add(runId);
      const token = String(c.peekCachedApprovalToken(runId) || "");
      const planSummary = String(
        entry.plan_summary || entry.summary || entry.goal || entry.approval?.plan_summary || "(plan)"
      );
      const expires = entry.expires_at || entry.approval?.expires_at || "";
      return {
        label: planSummary.slice(0, 80) || runId,
        description: token
          ? (expires ? `expires ${expires}` : "token ready")
          : "token not in this session — paste required",
        detail: runId,
        runId,
        token,
        planSummary,
        calls: plannedCalls(entry.steps),
      };
    })
    .filter((x: PendingApprovalItem | null): x is PendingApprovalItem => x !== null);
}

export async function resolveToken(c: LatticeAIClient, item: PendingApprovalItem): Promise<string | undefined> {
  const cached = c.peekCachedApprovalToken(item.runId);
  if (cached) return cached;
  const pasted = await vscode.window.showInputBox({
    prompt: `Paste approval token for run ${item.runId.slice(0, 12)}…`,
    placeHolder: "token from the pause response or web UI",
    ignoreFocusOut: true,
    password: true,
  });
  if (pasted) c.cacheApprovalToken(item.runId, pasted);
  return pasted || undefined;
}

export async function showPendingApprovals(c: LatticeAIClient, approveSelected: boolean) {
  try {
    const pending = await fetchPendingApprovals(c);
    if (!pending.length) {
      vscode.window.showInformationMessage("Lattice AI: No pending agent approvals.");
      return;
    }
    if (!approveSelected) {
      const lines = pending.map((p) => `• ${p.planSummary} (${p.runId.slice(0, 8)}…)`).join("\n");
      const openWeb = "Open Web UI";
      const pick = await vscode.window.showInformationMessage(
        `Lattice AI: ${pending.length} pending approval(s).\n${lines}`,
        openWeb
      );
      if (pick === openWeb) {
        const base = c.serverOrigin;
        await vscode.env.openExternal(vscode.Uri.parse(`${base.replace(/\/$/, "")}/app`));
      }
      return;
    }
    const chosen = await vscode.window.showQuickPick(pending, {
      placeHolder: "Select a paused agent run to approve",
      matchOnDescription: true,
      matchOnDetail: true,
    });
    if (!chosen || !await agreesToCalls(chosen)) return;
    await submitApproval(c, chosen, true);
  } catch (err: any) {
    vscode.window.showErrorMessage(`Lattice AI approval failed: ${err?.message || err}`);
  }
}

export async function rejectPendingApproval(c: LatticeAIClient) {
  try {
    const pending = await fetchPendingApprovals(c);
    if (!pending.length) {
      vscode.window.showInformationMessage("Lattice AI: No pending agent approvals.");
      return;
    }
    const chosen = await vscode.window.showQuickPick(pending, {
      placeHolder: "Select a paused agent run to reject",
    });
    if (!chosen) return;
    await submitApproval(c, chosen, false);
  } catch (err: any) {
    vscode.window.showErrorMessage(`Lattice AI reject failed: ${err?.message || err}`);
  }
}


export async function submitApproval(c: LatticeAIClient, item: PendingApprovalItem, approved: boolean): Promise<void> {
  const token = await resolveToken(c, item);
  if (!token) return;
  const result = await vscode.window.withProgress(
    { location: vscode.ProgressLocation.Notification, title: "Lattice AI: Submitting approval decision..." },
    () => c.resumeAgent({ run_id: item.runId, approval_token: token, approved })
  );
  await vscode.commands.executeCommand("ltcai.refreshReview");
  const status = String(result?.status || (approved ? "approved" : "cancelled"));
  const response = String(result?.response || result?.final_message || status);
  vscode.window.showInformationMessage(`Lattice AI: ${status} — ${response.slice(0, 200)}`);
}
