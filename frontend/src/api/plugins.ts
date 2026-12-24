import { post } from "./base";

export type PluginActionRequest = { plugin_id: string; action: string; input: Record<string, unknown> };

export const runPluginAction = (body: PluginActionRequest) => post("/plugins/execute", body, {} as unknown);
