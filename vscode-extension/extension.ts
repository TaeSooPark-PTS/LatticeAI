import * as vscode from "vscode";
import { LatticeAIClient } from "./client";
import { BrainChatViewProvider } from "./ChatPanel";
import { FileProposals } from "./fileProposals";
import { migrateAuthToken, registerAuthTokenCommands, savedAuthToken } from "./secrets";
import { DEFAULT_SERVER_URL, defaultServerUrl, discoveredTokenFor } from "./discovery";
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
import { DocumentReporter } from "./documents";
import { loadModelSilently, refreshSyncStatus, updateStatusBar } from "./syncStatus";

export async function activate(context: vscode.ExtensionContext) {
  const config = vscode.workspace.getConfiguration("ltcai");
  const serverUrl = () => {
    const configured = vscode.workspace.getConfiguration("ltcai").inspect<string>("serverUrl");
    const chosen = configured?.workspaceFolderValue ?? configured?.workspaceValue ?? configured?.globalValue;
    return chosen?.trim() || defaultServerUrl();
  };
  const tokenFor = async (address: string) =>
    discoveredTokenFor(address) ?? await savedAuthToken(context.secrets);
  const migrate = async () => {
    await migrateAuthToken(context.secrets, vscode.workspace.getConfiguration("ltcai"));
  };
  await migrate().catch(() => {
    vscode.window.showWarningMessage("Lattice AI: Could not clear legacy token settings. Run Migrate Legacy Auth Token to retry.");
  });
  setExtensionVersion(String(context.extension.packageJSON?.version || ""));

  const confirmServer = async (address: string) => {
    let url: URL;
    try {
      url = new URL(address);
    } catch {
      return false;
    }
    if (!["http:", "https:"].includes(url.protocol) || url.username || url.password || url.search || url.hash) return false;
    const accept = "Connect";
    return await vscode.window.showWarningMessage(
      "Allow Lattice AI to send workspace requests and the saved token to " + url.origin + "?",
      { modal: true }, accept,
    ) === accept && address === serverUrl();
  };
  const initial = serverUrl();
  if (initial !== DEFAULT_SERVER_URL && initial !== defaultServerUrl() && !await confirmServer(initial)) {
    vscode.window.showWarningMessage("Lattice AI is disconnected. Check the server URL and reload the window.");
    return;
  }
  const initialToken = await tokenFor(initial);
  if (initial !== serverUrl()) return;
  const client = new LatticeAIClient(initial, initialToken);
  let generation = 0;
  let connected = initial;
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
    vscode.workspace.onDidChangeConfiguration(async (event) => {
      if (event.affectsConfiguration("ltcai.serverUrl")) {
        const next = serverUrl();
        const turn = ++generation;
        connected = "";
        client.setBaseUrl("");
        if (!await confirmServer(next)) {
          vscode.window.showWarningMessage("Lattice AI is disconnected. Review the server URL to reconnect.");
          return;
        }
        const token = await tokenFor(next);
        if (turn !== generation || next !== serverUrl()) return;
        client.connect(next, token);
        connected = next;
        void refreshSyncStatus(false);
        void vscode.commands.executeCommand("ltcai.refreshReview");
      }
    }),
    context.secrets.onDidChange(async (event) => {
      if (event.key !== "ltcai.authToken") return;
      if (!connected || connected !== serverUrl()) return;
      const turn = ++generation;
      const token = await tokenFor(connected);
      if (turn !== generation || connected !== serverUrl()) return;
      client.setAuthToken(token);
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
  context.subscriptions.push(new DocumentReporter(client));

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
