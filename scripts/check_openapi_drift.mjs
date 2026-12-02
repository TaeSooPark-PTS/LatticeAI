#!/usr/bin/env node
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const repo = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const tempRoot = mkdtempSync(join(tmpdir(), "ltcai-openapi-check-"));
const generatedTypes = join(tempRoot, "openapi.ts");

function runNode(script, args) {
  const result = spawnSync(process.execPath, [script, ...args], {
    cwd: repo,
    env: process.env,
    stdio: "inherit",
  });
  if (result.error) throw result.error;
  if (result.status !== 0) {
    throw new Error(`${script} exited with status ${result.status ?? "unknown"}`);
  }
}

try {
  const committedSchema = join(repo, "frontend", "openapi.json");
  const committedTypes = join(repo, "frontend", "src", "api", "openapi.ts");
  runNode(join(repo, "scripts", "generate_openapi_types.mjs"), [
    committedSchema,
    "-o",
    generatedTypes,
  ]);
  if (!readFileSync(generatedTypes).equals(readFileSync(committedTypes))) {
    console.error("OpenAPI generated TypeScript client is stale: frontend/src/api/openapi.ts");
    console.error("Run `npm run frontend:openapi` and commit the updated file.");
    process.exitCode = 1;
  } else {
    console.log("OpenAPI schema and TypeScript client are synchronized.");
  }
} finally {
  rmSync(tempRoot, { recursive: true, force: true });
}
