import { readFileSync } from "node:fs";

export function rows(text) {
  return text.split("\n").map((line) => line.split("\t")[1].trim());
}

if (process.argv[2]) {
  console.log(rows(readFileSync(process.argv[2], "utf8")).length);
}
