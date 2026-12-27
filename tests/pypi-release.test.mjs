import assert from "node:assert/strict";
import test from "node:test";
import { pypiReleaseComplete } from "../scripts/pypi_release.mjs";

const version = "1.2.3";
const wheel = "ltcai-1.2.3-py3-none-any.whl";
const source = "ltcai-1.2.3.tar.gz";
const check = request => pypiReleaseComplete(version, "dist/" + wheel, "dist/" + source, request);
const listed = (...names) => check(async () => Response.json({
  urls: names.map(filename => ({ filename })),
}));

test("PyPI must list both expected distribution names", async () => {
  assert.equal(await listed(source, wheel), true);
  assert.equal(await listed(source), false);
  assert.equal(await listed(wheel), false);
  assert.equal(await listed(wheel, wheel, "ltcai-1.2.4.tar.gz"), false);
  assert.equal(await listed(), false);
});

test("a missing PyPI version allows the initial upload", async () => {
  assert.equal(await check(async () => new Response(null, { status: 404 })), false);
});

test("lookup failures never authorize a PyPI upload", async () => {
  await assert.rejects(check(async () => { throw new Error("offline"); }), /offline/);
  for (const status of [401, 429, 503]) {
    await assert.rejects(check(async () => new Response(null, { status })), new RegExp(String(status)));
  }
  await assert.rejects(check(async () => Response.json({})), /urls/);
  await assert.rejects(check(async () => Response.json({ urls: [{}] })), /urls/);
  await assert.rejects(check(async () => new Response("malformed JSON")), SyntaxError);
});
