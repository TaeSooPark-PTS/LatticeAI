const test = require("node:test");
const assert = require("node:assert/strict");
const path = require("node:path");
const { pathToFileURL } = require("node:url");

const gate = () => import(pathToFileURL(path.join(__dirname, "..", "scripts", "check_no_comments.mjs")).href);

test("tagged WHY rationale comments pass while ordinary comments are still caught", async () => {
  const { rustCommentLines, isAllowedLineComment } = await gate();
  const rust = [
    "/// Documented item.",
    "// WHY: the kernel rejects zero-length reads here.",
    "fn f() {}",
    "// TODO: tidy",
    "// WHY:",
    "// SAFETY: the pointer is live.",
  ].join("\n");
  assert.deepEqual(rustCommentLines(rust), [4, 5]);
  assert.equal(isAllowedLineComment("// WHY: keeps the request simple for CORS"), true);
  assert.equal(isAllowedLineComment("// why: lower case is not the tag"), false);
  assert.equal(isAllowedLineComment("/* WHY: block comments are not rationale */"), false);
});

test("every unsafe block and impl needs a SAFETY comment just above it", async () => {
  const { undocumentedUnsafeLines } = await gate();
  const rust = [
    "fn ok() {",
    "    // SAFETY: `fd` is owned here.",
    "    let rc = unsafe { close(fd) };",
    "}",
    "fn chained() {",
    "    let value = thing",
    "        // SAFETY: the element is borrowed from the live array.",
    "        .map(|item| unsafe { read(item) });",
    "}",
    "fn missing() {",
    "    let rc = unsafe { close(fd) };",
    "}",
    "// SAFETY: the handle is immutable.",
    "#[allow(dead_code)]",
    "unsafe impl Send for Handle {}",
    "unsafe impl Sync for Handle {}",
    "unsafe fn declared_only() {}",
  ].join("\n");
  assert.deepEqual(undocumentedUnsafeLines(rust), [11, 16]);
});
