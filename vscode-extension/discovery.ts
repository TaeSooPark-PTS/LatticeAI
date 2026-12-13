import * as fs from "fs";
import * as os from "os";
import * as path from "path";

export const DISCOVERY_ENV = "LATTICEAI_HOST_DISCOVERY";
export const DISCOVERY_SCHEMA = "lattice.host.v1";
export const DEFAULT_SERVER_URL = "http://127.0.0.1:4825";

export type HostDiscovery = {
  origin: string;
  port: number;
  token?: string;
  tokenPolicy: string;
};

const LOOPBACK = new Set(["localhost", "127.0.0.1", "[::1]", "::1"]);

export function discoveryPath(env: NodeJS.ProcessEnv = process.env): string | undefined {
  const explicit = env[DISCOVERY_ENV]?.trim();
  if (explicit) return explicit;
  const home = env.HOME?.trim() || env.USERPROFILE?.trim() || os.homedir();
  return home ? path.join(home, ".ltcai", "host.json") : undefined;
}

export function readHostDiscovery(file = discoveryPath()): HostDiscovery | undefined {
  if (!file) return undefined;
  let record: Record<string, unknown>;
  try {
    record = JSON.parse(fs.readFileSync(file, "utf8"));
  } catch {
    return undefined;
  }
  if (record?.schema !== DISCOVERY_SCHEMA) return undefined;
  const port = Number(record.port);
  const origin = typeof record.origin === "string" ? record.origin : "";
  if (!Number.isInteger(port) || port <= 0 || port > 65535 || origin !== `http://127.0.0.1:${port}`) return undefined;
  const token = typeof record.token === "string" && record.token.trim() ? record.token.trim() : undefined;
  return { origin, port, token, tokenPolicy: String(record.token_policy ?? "off") };
}

export function isLoopbackServer(address: string): boolean {
  try {
    return LOOPBACK.has(new URL(address).hostname);
  } catch {
    return false;
  }
}

export function discoveredTokenFor(address: string, record: HostDiscovery | null | undefined = readHostDiscovery()): string | undefined {
  if (!record?.token || !isLoopbackServer(address)) return undefined;
  let url: URL;
  try {
    url = new URL(address);
  } catch {
    return undefined;
  }
  const port = Number(url.port || (url.protocol === "https:" ? 443 : 80));
  return port === record.port ? record.token : undefined;
}

export function defaultServerUrl(record: HostDiscovery | null | undefined = readHostDiscovery()): string {
  return record?.origin || DEFAULT_SERVER_URL;
}
