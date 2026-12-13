import { existsSync } from "node:fs";

if (existsSync("rust/fixtures/openapi/_index.json")) await import("./compose_openapi.mjs");
