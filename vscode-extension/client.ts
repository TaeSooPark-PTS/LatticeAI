import * as http from "http";
import * as https from "https";

export interface ModelInfo {
  id: string;
  name?: string;
  model_name?: string;
  tag: string;
  size: string;
  source_country?: string;
  source_company?: string;
  execution_method?: string;
  internet_requirement?: string;
}

const MAX_APPROVAL_TOKENS = 256;
const APPROVAL_TOKEN_TTL_MS = 30 * 60 * 1000;
const REQUEST_TIMEOUT_MS = 30_000;
const STREAM_TIMEOUT_MS = 120_000;

interface CachedToken {
  token: string;
  expiresAt: number;
}

function pruneApprovalTokenCache(approvalTokenCache: Map<string, CachedToken>, now: number): void {
  for (const [key, entry] of approvalTokenCache.entries()) {
    if (entry.expiresAt <= now) {
      approvalTokenCache.delete(key);
    }
  }
  while (approvalTokenCache.size >= MAX_APPROVAL_TOKENS) {
    const oldestKey = approvalTokenCache.keys().next().value;
    if (oldestKey === undefined) break;
    approvalTokenCache.delete(oldestKey);
  }
}

export class LatticeAIClient {
  private connectionVersion = 0;

  private invalidateConnection(): void {
    this.approvalTokenCache.clear();
    this.connectionVersion++;
  }

  private checkConnection(version: number): void {
    if (version !== this.connectionVersion) throw new Error("Lattice AI connection changed. Retry on the current server.");
  }

  private readonly approvalTokenCache = new Map<string, CachedToken>();
  constructor(private baseUrl: string, private authToken?: string) { }

  get serverOrigin(): string {
    return new URL(this.baseUrl).origin;
  }

  setBaseUrl(baseUrl: string): void {
    if (this.baseUrl !== baseUrl || !baseUrl) this.connect(baseUrl);
  }

  connect(baseUrl: string, authToken?: string): void {
    this.invalidateConnection();
    this.baseUrl = baseUrl;
    this.authToken = baseUrl ? authToken?.trim() || undefined : undefined;
  }

  setAuthToken(authToken?: string): void {
    if (!this.baseUrl) return;
    const token = authToken?.trim() || undefined;
    if (this.authToken !== token) this.invalidateConnection();
    this.authToken = token;
  }

  private authHeaders(extra: Record<string, string | number> = {}): Record<string, string | number> {
    const marked = { ...extra, "X-Lattice-Client": "vscode" };
    if (this.authToken) {
      return { ...marked, Authorization: `Bearer ${this.authToken}` };
    }
    return marked;
  }

  cacheApprovalToken(runId: string, token: string): void {
    if (!runId || !token) return;
    const now = Date.now();
    pruneApprovalTokenCache(this.approvalTokenCache, now);
    this.approvalTokenCache.set(runId, { token, expiresAt: now + APPROVAL_TOKEN_TTL_MS });
  }

  peekCachedApprovalToken(runId: string): string | undefined {
    const entry = this.approvalTokenCache.get(runId);
    if (!entry) return undefined;
    if (entry.expiresAt > Date.now()) return entry.token;
    this.clearCachedApprovalToken(runId);
    return undefined;
  }

  takeCachedApprovalToken(runId: string): string | undefined {
    const token = this.peekCachedApprovalToken(runId);
    this.clearCachedApprovalToken(runId);
    return token;
  }

  clearCachedApprovalToken(runId: string): void {
    this.approvalTokenCache.delete(runId);
  }

  async codeOutline(filename: string, text: string, firstLine: number): Promise<{
    language: string; partial: boolean; spans: Array<{ kind: string; start: number; end: number }>;
  }> {
    return this._post("/agents/api/code/outline", { filename, text, first_line: firstLine });
  }

  async health(): Promise<any> {
    return this._get("/health");
  }

  async isAlive(): Promise<boolean> {
    try {
      await this.health();
      return true;
    } catch {
      return false;
    }
  }


  async listModels(): Promise<{ recommended: ModelInfo[]; loaded: string[]; current: string }> {
    return this._get("/models");
  }

  async getCurrentModel(): Promise<string> {
    const models = await this.listModels();
    return models.current;
  }

  async loadModel(modelId: string, adapterPath?: string): Promise<any> {
    return this._post("/models/load", { model_id: modelId, adapter_path: adapterPath });
  }


  async unloadModel(modelId: string): Promise<any> {
    return this._delete(`/models/unload/${encodeURIComponent(modelId)}`);
  }


  async generate(
    message: string,
    context?: string,
    maxTokens = 2048,
    temperature = 0.2
  ): Promise<string> {
    const res = await this._post("/chat", {
      message,
      context,
      max_tokens: maxTokens,
      temperature,
      stream: false,
    });
    return res.response as string;
  }

  async chat(
    message: string,
    context?: string,
    maxTokens = 2048,
    temperature = 0.2
  ): Promise<any> {
    return this._post("/chat", {
      message,
      context,
      max_tokens: maxTokens,
      temperature,
      stream: false,
      source: "vscode",
    });
  }

  async *streamGenerate(
    message: string,
    context?: string,
    maxTokens = 2048,
    temperature = 0.2,
    options: { signal?: AbortSignal; onGrounding?: (payload: unknown) => void } = {}
  ): AsyncGenerator<string> {
    const body = JSON.stringify({
      message,
      context,
      max_tokens: maxTokens,
      temperature,
      stream: true,
      source: "vscode",
    });

    const version = this.connectionVersion;
    for await (const { data } of this._streamEvents("/chat", body, options.signal)) {
      this.checkConnection(version);
      if (data?.error) throw new Error(String(data.error));
      if (data?.grounding) options.onGrounding?.(data);
      if (typeof data?.chunk === "string" && data.chunk) yield data.chunk;
    }
  }


  async garden(rawData: string, category?: string): Promise<any> {
    return this._post("/garden", { raw_data: rawData, category });
  }

  async gardenTree(): Promise<any> {
    return this._get("/garden/tree");
  }


  async sendToWorkspace(payload: {
    action: string;
    file_path?: string;
    language?: string;
    content?: string;
    selection?: string;
    prompt?: string;
    extension_version?: string;
    workspace_folder?: string;
  }): Promise<any> {
    return this._post("/workspace/vscode/send", payload);
  }

  async workspaceStatus(): Promise<any> {
    return this._get("/workspace/vscode/status");
  }

  async reportWorkspaceStatus(payload: {
    status: string;
    index_status?: string;
    workspace_folder?: string;
    extension_version?: string;
    active_file?: string;
    detail?: string;
  }): Promise<any> {
    return this._post("/workspace/vscode/status", payload);
  }


  async runAgent(message: string, opts: {
    human_in_loop?: boolean;
    planning_model?: string;
    executing_model?: string;
    reviewing_model?: string;
  } = {}): Promise<any> {
    const version = this.connectionVersion;
    const result = await this._post("/agent", {
      message,
      source: "vscode",
      human_in_loop: opts.human_in_loop ?? false,
      planning_model: opts.planning_model,
      executing_model: opts.executing_model,
      reviewing_model: opts.reviewing_model,
    });
    this.checkConnection(version);
    const status = String(result?.status || "");
    if (status === "awaiting_approval" || status === "waiting_approval") {
      const runId = String(result?.run_id || result?.context_id || "");
      const token = String(result?.approval?.token || "");
      this.cacheApprovalToken(runId, token);
    }
    return result;
  }

  async listApprovals(): Promise<any> {
    return this._get("/agent/approvals");
  }

  async resumeAgent(payload: {
    run_id?: string;
    approval_token?: string;
    context_id?: string;
    approved?: boolean;
    approve?: boolean;
    edited_plan?: any;
  }): Promise<any> {
    const runId = payload.run_id || payload.context_id || "";
    const cached = runId ? this.takeCachedApprovalToken(runId) : undefined;
    const token = payload.approval_token || cached;
    const body: any = {
      run_id: payload.run_id,
      approval_token: token,
      context_id: payload.context_id,
      approved: payload.approved ?? payload.approve ?? true,
      edited_plan: payload.edited_plan,
    };
    body.approve = body.approved;
    return this._post("/agent/resume", body);
  }

  async runAgentLive(
    message: string,
    onStep: (step: any) => void,
    opts: { human_in_loop?: boolean; project_id?: string } = {}
  ): Promise<any> {
    const body = JSON.stringify({
      message,
      source: "vscode",
      stream: true,
      human_in_loop: opts.human_in_loop ?? false,
      project_id: opts.project_id,
    });
    const version = this.connectionVersion;
    let final: any = null;
    for await (const frame of this._streamEvents("/agent", body)) {
      this.checkConnection(version);
      if (frame.event === "agent_step") {
        onStep(frame.data);
        continue;
      }
      if (frame.data && typeof frame.data === "object" && frame.data.agent) {
        final = frame.data.agent;
      }
    }
    this.checkConnection(version);
    if (final) {
      const status = String(final?.status || "");
      if (status === "awaiting_approval" || status === "waiting_approval") {
        this.cacheApprovalToken(
          String(final?.run_id || final?.context_id || ""),
          String(final?.approval?.token || "")
        );
      }
    }
    return final;
  }


  async evidenceActions(question: string, sourceIds: string[], language = "ko"): Promise<any> {
    return this._post("/api/evidence/actions", {
      question,
      source_ids: sourceIds,
      language,
    });
  }


  async listProposals(): Promise<any> {
    return this._get("/api/proposals");
  }

  async proposal(itemId: string): Promise<any> {
    return this._get(`/api/proposals/${encodeURIComponent(itemId)}`);
  }

  async listMemories(): Promise<any> {
    return this._get("/workspace/memories");
  }

  async approveProposal(itemId: string): Promise<any> {
    return this._post(`/api/proposals/${encodeURIComponent(itemId)}/approve`, {});
  }

  async rejectProposal(itemId: string, reason = ""): Promise<any> {
    return this._post(`/api/proposals/${encodeURIComponent(itemId)}/reject`, { reason });
  }


  async ingestFolder(payload: {
    path: string;
    recursive?: boolean;
    approved?: boolean;
    approval_token?: string;
    background?: boolean;
  }): Promise<any> {
    return this._post("/api/ingestion/folder", {
      path: payload.path,
      recursive: payload.recursive ?? true,
      approved: payload.approved ?? false,
      approval_token: payload.approval_token,
      background: payload.background ?? true,
    });
  }

  async ingestionJob(jobId: string): Promise<any> {
    return this._get(`/api/ingestion/jobs/${encodeURIComponent(jobId)}`);
  }


  async reportDocument(report: { client: "vscode"; on?: boolean; document?: object }): Promise<any> {
    return this._post("/api/documents/reports", report);
  }

  async setupScan(): Promise<any> {
    return this._get("/setup/scan");
  }


  private _get(path: string): Promise<any> {
    return new Promise((resolve, reject) => {
      const url = new URL(this.baseUrl + path);
      const mod = url.protocol === "https:" ? https : http;
      let settled = false;
      const finish = (err: Error | null, value?: any) => {
        if (settled) return;
        settled = true;
        if (err) reject(err);
        else resolve(value);
      };
      const req = mod.request(
        {
          hostname: url.hostname,
          port: url.port || (url.protocol === "https:" ? 443 : 80),
          path: url.pathname + url.search,
          method: "GET",
          timeout: REQUEST_TIMEOUT_MS,
          headers: this.authHeaders(),
        },
        (res) => {
          let data = "";
          res.on("data", (c) => (data += c));
          res.on("error", (err) => finish(err));
          res.on("aborted", () => finish(new Error("Response stream aborted")));
          res.on("close", () => {
            if (!res.complete) finish(new Error("Response closed prematurely"));
          });
          res.on("end", () => {
            let parsed: any;
            try { parsed = JSON.parse(data); } catch { parsed = undefined; }
            const status = res.statusCode ?? 0;
            if (status >= 400) {
              const detail = parsed?.detail ?? parsed?.error ?? data;
              const error: any = new Error(String(detail || `HTTP ${status}`));
              error.status = status;
              finish(error);
              return;
            }
            if (parsed === undefined) finish(new Error(data || "Invalid JSON response"));
            else finish(null, parsed);
          });
        }
      );
      req.on("timeout", () => req.destroy(new Error(`Request timed out after ${REQUEST_TIMEOUT_MS}ms`)));
      req.on("error", (err) => finish(err));
      req.end();
    });
  }

  private _post(path: string, body: any): Promise<any> {
    return new Promise((resolve, reject) => {
      const bodyStr = JSON.stringify(body);
      const url = new URL(this.baseUrl + path);
      const mod = url.protocol === "https:" ? https : http;
      let settled = false;
      const finish = (err: Error | null, value?: any) => {
        if (settled) return;
        settled = true;
        if (err) reject(err);
        else resolve(value);
      };
      const req = mod.request(
        {
          hostname: url.hostname,
          port: url.port || (url.protocol === "https:" ? 443 : 80),
          path: url.pathname + url.search,
          method: "POST",
          timeout: REQUEST_TIMEOUT_MS,
          headers: this.authHeaders({
            "Content-Type": "application/json",
            "Content-Length": Buffer.byteLength(bodyStr),
          }),
        },
        (res) => {
          let data = "";
          res.on("data", (c) => (data += c));
          res.on("error", (err) => finish(err));
          res.on("aborted", () => finish(new Error("Response stream aborted")));
          res.on("close", () => {
            if (!res.complete) finish(new Error("Response closed prematurely"));
          });
          res.on("end", () => {
            let parsed: any;
            try { parsed = JSON.parse(data); } catch { parsed = undefined; }
            const status = res.statusCode ?? 0;
            if (status >= 400) {
              const detail = parsed?.detail ?? parsed?.error ?? data;
              const error: any = new Error(String(detail || `HTTP ${status}`));
              error.status = status;
              finish(error);
              return;
            }
            if (parsed === undefined) finish(new Error(data || "Invalid JSON response"));
            else finish(null, parsed);
          });
        }
      );
      req.on("timeout", () => req.destroy(new Error(`Request timed out after ${REQUEST_TIMEOUT_MS}ms`)));
      req.on("error", (err) => finish(err));
      req.write(bodyStr);
      req.end();
    });
  }

  private async *_streamEvents(
    path: string,
    body: string,
    signal?: AbortSignal
  ): AsyncGenerator<{ event: string; data: any }> {
    const url = new URL(this.baseUrl + path);
    const mod = url.protocol === "https:" ? https : http;

    signal?.throwIfAborted();
    const frames: Array<{ event: string; data: any }> = [];
    let resolve: (() => void) | null = null;
    let done = false;
    let failure: Error | null = null;

    const wake = () => {
      resolve?.();
      resolve = null;
    };

    const req = mod.request(
      {
        hostname: url.hostname,
        port: url.port || (url.protocol === "https:" ? 443 : 80),
        path: url.pathname + url.search,
        method: "POST",
        timeout: STREAM_TIMEOUT_MS,
        headers: this.authHeaders({
          "Content-Type": "application/json",
          "Content-Length": Buffer.byteLength(body),
        }),
      },
      (res) => {
        if ((res.statusCode ?? 500) >= 400) {
          failure = new Error(`HTTP ${res.statusCode}`);
          (failure as any).status = res.statusCode;
          done = true;
          wake();
          res.resume();
          return;
        }
        let buffer = "";
        let pendingEvent = "message";
        res.setEncoding("utf8");
        res.on("data", (raw: string) => {
          buffer += raw;
          const lines = buffer.split("\n");
          buffer = lines.pop() ?? "";
          for (const line of lines) {
            if (line.startsWith("event: ")) {
              pendingEvent = line.slice(7).trim();
              continue;
            }
            if (!line.startsWith("data: ")) continue;
            const payload = line.slice(6).trim();
            const event = pendingEvent;
            pendingEvent = "message";
            if (payload === "[DONE]") {
              done = true;
            } else {
              try {
                frames.push({ event, data: JSON.parse(payload) });
              } catch {}
            }
            wake();
          }
        });
        res.on("error", (err) => { failure = err; done = true; wake(); });
        res.on("aborted", () => {
          if (!done) failure = failure ?? new Error("Stream aborted");
          done = true;
          wake();
        });
        res.on("close", () => {
          if (!done && !res.complete) {
            failure = failure ?? new Error("Stream closed prematurely");
          }
          done = true;
          wake();
        });
        res.on("end", () => {
          if (!done && path === "/chat" && !signal?.aborted) {
            failure = failure ?? new Error("Chat stream ended before completion");
          }
          done = true;
          wake();
        });
      }
    );

    req.on("timeout", () => req.destroy(new Error(`Stream timed out after ${STREAM_TIMEOUT_MS}ms`)));
    req.on("error", (err) => { failure = err; done = true; wake(); });
    const abort = () => req.destroy(new Error("Stream stopped"));
    signal?.addEventListener("abort", abort, { once: true });
    try {
      req.end(body);
      while (!done || frames.length > 0) {
        signal?.throwIfAborted();
        if (frames.length === 0) {
          await new Promise<void>((r) => { resolve = r; });
          signal?.throwIfAborted();
        }
        while (frames.length > 0) {
          signal?.throwIfAborted();
          yield frames.shift()!;
        }
      }
      if (failure) throw failure;
    } finally {
      signal?.removeEventListener("abort", abort);
      req.destroy();
    }
  }

  private _delete(path: string): Promise<any> {
    return new Promise((resolve, reject) => {
      const url = new URL(this.baseUrl + path);
      const mod = url.protocol === "https:" ? https : http;
      let settled = false;
      const finish = (err: Error | null, value?: any) => {
        if (settled) return;
        settled = true;
        if (err) reject(err);
        else resolve(value);
      };
      const req = mod.request(
        {
          hostname: url.hostname,
          port: url.port || (url.protocol === "https:" ? 443 : 80),
          path: url.pathname + url.search,
          method: "DELETE",
          timeout: REQUEST_TIMEOUT_MS,
          headers: this.authHeaders(),
        },
        (res) => {
          let data = "";
          res.on("data", (c) => (data += c));
          res.on("error", (err) => finish(err));
          res.on("aborted", () => finish(new Error("Response stream aborted")));
          res.on("close", () => {
            if (!res.complete) finish(new Error("Response closed prematurely"));
          });
          res.on("end", () => {
            let parsed: any;
            try { parsed = JSON.parse(data); } catch { parsed = undefined; }
            const status = res.statusCode ?? 0;
            if (status >= 400) {
              const detail = parsed?.detail ?? parsed?.error ?? data;
              const error: any = new Error(String(detail || `HTTP ${status}`));
              error.status = status;
              finish(error);
              return;
            }
            if (parsed === undefined) finish(new Error(data || "Invalid JSON response"));
            else finish(null, parsed);
          });
        }
      );
      req.on("timeout", () => req.destroy(new Error(`Request timed out after ${REQUEST_TIMEOUT_MS}ms`)));
      req.on("error", (err) => finish(err));
      req.end();
    });
  }
}
