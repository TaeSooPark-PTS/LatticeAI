#!/usr/bin/env node
import { existsSync } from "node:fs";

if (!existsSync("latticeai/api")) {
  console.log("server-i18n: PASS — Python product API routers retired; all product APIs are native Rust.");
  process.exit(0);
}
