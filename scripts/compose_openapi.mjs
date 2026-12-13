import { readFileSync, writeFileSync } from "node:fs";
import { isDeepStrictEqual } from "node:util";
import { generateOpenApiTypes } from "./generate_openapi_types.mjs";

const read = (path) => JSON.parse(readFileSync(path, "utf8"));
const fragment = (file) => read("rust/fixtures/openapi/" + file);
const spec = fragment("_envelope.json").spec;
spec.info.version = read("package.json").version;
spec.paths = {};
function merge(target, source) {
  for (const [key, value] of Object.entries(source)) {
    if (Object.hasOwn(target, key) && !isDeepStrictEqual(target[key], value)) {
      throw new Error("Conflicting OpenAPI definition for " + key);
    }
    target[key] = value;
  }
}
for (const { file } of fragment("_index.json").fragments) {
  const family = fragment(file);
  for (const [path, methods] of Object.entries(family.paths)) {
    merge(spec.paths[path] ??= {}, methods);
  }
  merge(spec.components.schemas, family.components.schemas);
}
const sort = (_, value) => value && typeof value === "object" && !Array.isArray(value)
  ? Object.fromEntries(Object.keys(value).sort().map((key) => [key, value[key]])) : value;
const schema = JSON.stringify(spec, sort, 2) + "\n";
const types = generateOpenApiTypes(JSON.parse(schema));
for (const [file, output] of [["frontend/openapi.json", schema], ["frontend/src/api/openapi.ts", types]]) {
  if (process.argv.includes("--check")) {
    if (readFileSync(file, "utf8") !== output) throw new Error("Regenerate " + file + " with npm run frontend:openapi");
  } else {
    writeFileSync(file, output);
  }
}
