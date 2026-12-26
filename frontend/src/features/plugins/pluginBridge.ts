import {
  parsePluginRequest,
  PLUGIN_CONNECT,
  PLUGIN_PROTOCOL_VERSION,
  type PluginContext,
  type PluginEvent,
  type PluginNotice,
  type PluginReply,
  type PluginRequest,
} from "./pluginProtocol";

export const MAX_PENDING_ACTIONS = 8;
export const MAX_MESSAGES_PER_SECOND = 120;

export type PluginBridgeHost = {
  actions: readonly string[];
  context: () => PluginContext;
  resize: (height: number) => void;
  notify: (notice: PluginNotice) => void;
  runAction: (action: string, input: Record<string, unknown>) => Promise<{ ok: boolean; data: unknown }>;
  connected: () => void;
};

export class PluginBridge {
  private port: MessagePort;
  private pending = 0;
  private windowStart = 0;
  private received = 0;
  private live = true;

  constructor(target: Window, private host: PluginBridgeHost) {
    const channel = new MessageChannel();
    this.port = channel.port1;
    this.port.onmessage = (event) => void this.receive(event.data);
    // WHY: a sandboxed frame has an opaque origin, so "*" is the only target that reaches it; the message holds no secret.
    target.postMessage({ type: PLUGIN_CONNECT, version: PLUGIN_PROTOCOL_VERSION }, "*", [channel.port2]);
  }

  pushContext() {
    this.send({ event: "context", data: this.host.context() });
  }

  close() {
    this.live = false;
    this.port.onmessage = null;
    this.port.close();
  }

  private send(message: PluginReply | PluginEvent) {
    if (this.live) this.port.postMessage(message);
  }

  private overRate(): boolean {
    const now = performance.now();
    if (now - this.windowStart >= 1000) {
      this.windowStart = now;
      this.received = 0;
    }
    this.received += 1;
    return this.received > MAX_MESSAGES_PER_SECOND;
  }

  private async receive(data: unknown) {
    if (this.overRate()) {
      if (this.received === MAX_MESSAGES_PER_SECOND + 1) {
        this.send({ id: null, ok: false, error: "too_many_requests" });
      }
      return;
    }
    const parsed = parsePluginRequest(data, this.host.actions);
    if (!parsed.ok) {
      this.send({ id: parsed.id, ok: false, error: parsed.error });
      return;
    }
    this.host.connected();
    this.send(await this.answer(parsed.request));
  }

  private async answer(request: PluginRequest): Promise<PluginReply> {
    const { id } = request;
    switch (request.method) {
      case "context.get":
        return { id, ok: true, result: this.host.context() };
      case "ui.resize":
        this.host.resize(request.height);
        return { id, ok: true, result: { height: request.height } };
      case "ui.notify":
        this.host.notify(request.notice);
        return { id, ok: true, result: null };
      case "action.run":
        return this.run(id, request.action, request.input);
    }
  }

  private async run(id: string, action: string, input: Record<string, unknown>): Promise<PluginReply> {
    if (this.pending >= MAX_PENDING_ACTIONS) return { id, ok: false, error: "too_many_requests" };
    this.pending += 1;
    try {
      const result = await this.host.runAction(action, input);
      return result.ok ? { id, ok: true, result: result.data } : { id, ok: false, error: "action_failed" };
    } catch {
      return { id, ok: false, error: "action_failed" };
    } finally {
      this.pending -= 1;
    }
  }
}
