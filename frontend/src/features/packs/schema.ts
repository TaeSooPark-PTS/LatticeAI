import type { Schema } from "@/api/packs";

export type Shape = "text" | "long" | "number" | "flag" | "choice" | "lines" | "group" | "list" | "json";

const scalar = (schema?: Schema) => ["string", "number", "integer"].includes(String(schema?.type)) && !schema?.enum;

export function shapeOf(schema: Schema): Shape {
  if (schema.enum || schema.const !== undefined) return "choice";
  if (schema.anyOf || schema.oneOf) return "json";
  switch (schema.type) {
    case "string": return (schema.maxLength ?? 0) > 400 ? "long" : "text";
    case "integer":
    case "number": return "number";
    case "boolean": return "flag";
    case "object": return schema.properties && Object.keys(schema.properties).length ? "group" : "json";
    case "array": {
      if (scalar(schema.items)) return "lines";
      return schema.items && ["group", "choice"].includes(shapeOf(schema.items)) ? "list" : "json";
    }
    default: return "json";
  }
}

export const choices = (schema: Schema) => schema.enum ?? [schema.const];

export function initial(schema: Schema, needed = true): unknown {
  if (schema.default !== undefined) return structuredClone(schema.default);
  if (!needed) return undefined;
  switch (shapeOf(schema)) {
    case "choice": return choices(schema)[0];
    case "flag": return false;
    case "text":
    case "long": return "";
    case "lines":
    case "list": return [];
    case "group": {
      const entries = Object.entries(schema.properties as Record<string, Schema>).map(([key, value]) => [key, initial(value, schema.required?.includes(key) ?? false)]);
      return Object.fromEntries(entries.filter(([, value]) => value !== undefined));
    }
    default: return undefined;
  }
}

export function fromLines(text: string, item?: Schema): unknown[] {
  const lines = text.split("\n").filter((line) => line.trim());
  if (item?.type === "string") return lines;
  return lines.map((line) => (Number.isFinite(Number(line)) ? Number(line) : line));
}

export const labelOf = (key: string) => key.replaceAll("_", " ").replace(/^./, (first) => first.toUpperCase());
