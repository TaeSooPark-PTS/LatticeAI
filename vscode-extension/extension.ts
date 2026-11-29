import * as vscode from "vscode";
import { LatticeAIClient } from "./client";
import { BrainChatViewProvider } from "./ChatPanel";
import { FileProposals } from "./fileProposals";
import { migrateAuthToken, registerAuthTokenCommands, savedAuthToken } from "./secrets";
import { BrainCodeActions, registerStudioTrees } from "./studioTrees";
import { registerCommands } from "./commands";
import { DiffContentProvider } from "./editorActions";
import {
  setClient,
  setExtensionVersion,
  setStatusBar,
  setSyncStatusBar,
  setSyncTimer,
  syncTimer,
} from "./extensionState";
import { loadModelSilently, refreshSyncStatus, updateStatusBar } from "./syncStatus";

export async function activate(context: vscode.ExtensionContext) {
  const config = vscode.workspace.getConfiguration("ltcai");
  const serverUrl = () => vscode.workspace.getConfiguration("ltcai").get<string>("serverUrl") ?? "http://localhost:4825";
  const migrate = async () => {
    await migrateAuthToken(context.secrets, vscode.workspace.getConfiguration("ltcai"));
  };
  await migrate().catch(() => {
    vscode.window.showWarningMessage("Lattice AI: Could not clear legacy token settings. Run Migrate Legacy Auth Token to retry.");
  });
  setExtensionVersion(String(context.extension.packageJSON?.version || ""));

  const client = new LatticeAIClient(serverUrl(), await savedAuthToken(context.secrets));
  setClient(client);
  const drafts = new FileProposals();
  registerStudioTrees(context, client, drafts);
  registerAuthTokenCommands(context, migrate);
  context.subscriptions.push(
    drafts,
    vscode.workspace.registerTextDocumentContentProvider("ltcai-diff", new DiffContentProvider()),
    vscode.window.registerWebviewViewProvider("ltcai.brainChat", new BrainChatViewProvider(context.extensionUri, client), {
      webviewOptions: { retainContextWhenHidden: true },
    }),
    vscode.languages.registerCodeActionsProvider([{ scheme: "file" }, { scheme: "untitled" }, { scheme: "vscode-remote" }], new BrainCodeActions(), {
      providedCodeActionKinds: [vscode.CodeActionKind.QuickFix],
    }),
    vscode.workspace.onDidChangeConfiguration((event) => {
      if (event.affectsConfiguration("ltcai.serverUrl")) {
        client.setBaseUrl(serverUrl());
        void refreshSyncStatus(false);
        void vscode.commands.executeCommand("ltcai.refreshReview");
      }
    }),
    context.secrets.onDidChange(async (event) => {
      if (event.key !== "ltcai.authToken") return;
      client.setAuthToken(await savedAuthToken(context.secrets));
      void refreshSyncStatus(false);
      void vscode.commands.executeCommand("ltcai.refreshReview");
    }),
  );

  const statusBar = vscode.window.createStatusBarItem(vscode.StatusBarAlignment.Right, 100);
  setStatusBar(statusBar);
  statusBar.command = "ltcai.loadModel";
  statusBar.text = "$(loading~spin) Lattice AI";
  statusBar.show();
  context.subscriptions.push(statusBar);

  const syncStatusBar = vscode.window.createStatusBarItem(vscode.StatusBarAlignment.Right, 99);
  setSyncStatusBar(syncStatusBar);
  syncStatusBar.command = "ltcai.showSyncStatus";
  syncStatusBar.text = "$(sync~spin) Lattice sync";
  syncStatusBar.tooltip = "Checking Lattice AI workspace sync...";
  syncStatusBar.show();
  context.subscriptions.push(syncStatusBar);

  const defaultModel = (config.get<string>("defaultModel") ?? "").trim();
  if (config.get<boolean>("autoLoadModel") && defaultModel) {
    void loadModelSilently(defaultModel).catch((err) => {
      console.warn("Lattice AI auto-load model failed:", err);
      updateStatusBar(null);
    });
  } else {
    updateStatusBar(null);
  }

  registerCommands(context, drafts);

  let syncInFlight = false;
  const runSyncProbe = () => {
    if (syncInFlight) return;
    syncInFlight = true;
    void refreshSyncStatus(false)
      .catch((err) => console.warn("Lattice AI sync status refresh failed:", err))
      .finally(() => {
        syncInFlight = false;
      });
  };
  runSyncProbe();
  setSyncTimer(setInterval(runSyncProbe, 20_000));
  context.subscriptions.push({ dispose: () => syncTimer && clearInterval(syncTimer) });

  console.log("Lattice AI Knowledge OS extension activated.");
}

export function deactivate() { }
