import * as vscode from "vscode";
import type { LatticeAIClient } from "./client";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { nonce, escapeHtml } from "./webviewSecurity";
import { citedSourceIds, groundingBadge } from "./surface";
import { setLastRecall } from "./extensionState";

interface ChatPrompt {
  text: string;
  question?: string;
}

class BrainChatSession implements vscode.Disposable {
  private readonly subscriptions: vscode.Disposable[] = [];
  private editor = vscode.window.activeTextEditor;
  private contextVersion = 0;
  private stream?: AbortController;

  constructor(
    private readonly webview: vscode.Webview,
    extensionUri: vscode.Uri,
    private readonly client: LatticeAIClient,
    onReady: () => void = () => {},
  ) {
    this.subscriptions.push(
      vscode.window.onDidChangeActiveTextEditor((editor) => {
        if (!editor) return;
        if (this.editor?.document !== editor.document) this.contextVersion++;
        this.editor = editor;
        this.sendContext();
      }),
      vscode.workspace.onDidCloseTextDocument((document) => {
        if (this.editor?.document === document) {
          this.editor = undefined;
          this.contextVersion++;
          this.sendContext();
        }
      }),
      webview.onDidReceiveMessage(async (message) => {
        try {
          switch (message?.type) {
            case "ready":
              this.sendContext();
              onReady();
              await this.sendModel();
              break;
            case "pickModel":
              await vscode.commands.executeCommand("ltcai.loadModel");
              await this.sendModel();
              break;
            case "send":
              if (typeof message.text === "string") await this.submit(message.text, message.contextVersion === this.contextVersion);
              break;
            case "stop":
              this.stream?.abort();
              break;
            case "copy":
              if (typeof message.text === "string") await vscode.env.clipboard.writeText(message.text);
              break;
            case "insert": {
              if (typeof message.text !== "string") break;
              if (!this.editor) throw new Error("Open a text editor before inserting code.");
              const { selection } = this.editor;
              if (!await this.editor.edit((edit) => edit.replace(selection, message.text))) {
                throw new Error("The code could not be inserted.");
              }
              break;
            }
          }
        } catch (error) {
          this.post({ type: "error", message: String(error) });
        }
      }),
    );
    try {
      webview.html = readFileSync(join(extensionUri.fsPath, "chatPanel.html"), "utf8").replace(/{{nonce}}/g, escapeHtml(nonce()));
    } catch {
      webview.html = "<!doctype html><html><body>Chat is unavailable.</body></html>";
    }
  }

  post(message: object): void {
    void this.webview.postMessage(message);
  }

  private sendContext(): void {
    const document = this.editor?.document;
    this.post({ type: "context", label: document?.fileName.split(/[/\\]/).pop() ?? "", version: this.contextVersion });
  }

  private async sendModel(): Promise<void> {
    const current = await this.client.getCurrentModel().catch(() => "");
    this.post({ type: "model", current });
  }

  async submit(raw: string, attach = false, question?: string): Promise<void> {
    const text = raw.trim();
    if (!text) return;
    if (this.stream) {
      this.post({ type: "prefill", text });
      return;
    }
    const stream = new AbortController();
    this.stream = stream;
    const document = attach ? this.editor?.document : undefined;
    const context = document && `File: ${document.fileName}\n\n${document.getText().slice(0, 12000)}`;
    let grounding: unknown;
    this.post({ type: "start", text });
    try {
      for await (const chunk of this.client.streamGenerate(text, context, undefined, undefined, {
        signal: stream.signal,
        onGrounding: (payload) => { grounding = payload; },
      })) {
        this.post({ type: "chunk", chunk });
      }
      if (grounding) {
        const ids = groundingBadge(grounding).status === "supported" ? citedSourceIds(grounding) : [];
        setLastRecall({ question: question ?? text, sourceIds: ids });
        const badge = groundingBadge(grounding);
        const label = badge.status === "supported" ? "Grounded" : badge.status === "unknown" ? "Grounding unknown" : "Not grounded";
        const detail = badge.sources.slice(0, 3).join(", ") || badge.reason;
        this.post({ type: "grounding", text: detail ? `${label} — ${detail}` : label });
      }
    } catch (error) {
      if (!stream.signal.aborted) this.post({ type: "error", message: String(error) });
    } finally {
      this.stream = undefined;
      this.post({ type: "done", stopped: stream.signal.aborted });
    }
  }

  deliver(prompt: ChatPrompt): void {
    if (prompt.question) void this.submit(prompt.text, false, prompt.question);
    else this.post({ type: "prefill", text: prompt.text });
  }

  dispose(): void {
    this.stream?.abort();
    this.subscriptions.forEach((item) => item.dispose());
  }
}

export class ChatPanel {
  static currentPanel: ChatPanel | undefined;
  private static pendingMessage: ChatPrompt | undefined;
  private readonly session: BrainChatSession;
  private ready = false;

  static createOrShow(extensionUri: vscode.Uri, client: LatticeAIClient): void {
    const column = vscode.window.activeTextEditor ? vscode.ViewColumn.Beside : vscode.ViewColumn.One;
    if (ChatPanel.currentPanel) {
      ChatPanel.currentPanel.panel.reveal(column);
      return;
    }
    const panel = vscode.window.createWebviewPanel("ltcai.chat", "Lattice AI", column, {
      enableScripts: true,
      localResourceRoots: [],
      retainContextWhenHidden: true,
    });
    ChatPanel.currentPanel = new ChatPanel(panel, extensionUri, client);
  }

  static sendMessage(text: string, question?: string): void {
    const current = ChatPanel.currentPanel;
    if (current?.ready) current.session.deliver({ text, question });
    else ChatPanel.pendingMessage = { text, question };
  }

  private constructor(private readonly panel: vscode.WebviewPanel, extensionUri: vscode.Uri, client: LatticeAIClient) {
    this.session = new BrainChatSession(panel.webview, extensionUri, client, () => {
      this.ready = true;
      const pending = ChatPanel.pendingMessage;
      ChatPanel.pendingMessage = undefined;
      if (pending) this.session.deliver(pending);
    });
    panel.onDidDispose(() => {
      this.session.dispose();
      ChatPanel.currentPanel = undefined;
      ChatPanel.pendingMessage = undefined;
    });
  }
}

export class BrainChatViewProvider implements vscode.WebviewViewProvider {
  constructor(private readonly extensionUri: vscode.Uri, private readonly client: LatticeAIClient) {}

  resolveWebviewView(view: vscode.WebviewView): void {
    view.webview.options = { enableScripts: true, localResourceRoots: [] };
    const session = new BrainChatSession(view.webview, this.extensionUri, this.client);
    view.onDidDispose(() => session.dispose());
  }
}
