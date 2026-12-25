#!/usr/bin/env node
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdtempSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { connect } from "node:tls";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright";
import { startApp } from "./lib/packed_app.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const jpeg = Buffer.from("/9j/2wBDAAMCAgICAgMCAgIDAwMDBAYEBAQEBAgGBgUGCQgKCgkICQkKDA8MCgsOCwkJDRENDg8QEBEQCgwSExIQEw8QEBD/yQALCAABAAEBAREA/8wABgAQEAX/2gAIAQEAAD8A0s8g/9k=", "base64");

const keyOf = (host, port) => new Promise((done, failed) => {
  const socket = connect({ host, port, rejectUnauthorized: false }, () => {
    const spki = socket.getPeerX509Certificate().publicKey.export({ type: "spki", format: "der" });
    socket.end();
    done(createHash("sha256").update(spki).digest("base64"));
  }).on("error", failed);
});

async function device(on) {
  const { hostname } = new URL(on.origin);
  const numeric = new URL(on.numeric);
  const folder = mkdtempSync(path.join(os.tmpdir(), "lattice-device-"));
  const context = await chromium.launchPersistentContext(folder, {
    executablePath: process.env.LATTICE_BROWSER, locale: "ko-KR", viewport: { width: 390, height: 844 },
    args: ["--no-sandbox", "--no-proxy-server", `--host-resolver-rules=MAP ${hostname} ${numeric.hostname}`,
      `--ignore-certificate-errors-spki-list=${await keyOf(numeric.hostname, numeric.port)}`,
      "--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream"],
  });
  const close = async () => {
    await context.close();
    rmSync(folder, { recursive: true, force: true });
  };
  return { context, close };
}

async function finger(page) {
  const session = await page.context().newCDPSession(page);
  await session.send("WebAuthn.enable");
  const { authenticatorId } = await session.send("WebAuthn.addVirtualAuthenticator", {
    options: { protocol: "ctap2", transport: "internal", hasUserVerification: true, isUserVerified: true, hasResidentKey: true },
  });
  return known => session.send("WebAuthn.setUserVerified", { authenticatorId, isUserVerified: known });
}

async function open(app, pack) {
  await app.install(pack);
  return (await app.call("POST", "/api/packs/nearby/on", { pack, minutes: 5 })).on;
}

const link = async (app, { output, run }) => {
  const { file, ...nearby } = output.nearby;
  const share = file === undefined ? {} : { share: { run, index: file } };
  return (await app.call("POST", "/api/packs/nearby/links", { ...nearby, ...share })).url;
};

async function take(app, slot) {
  const { boxes } = await app.call("GET", "/api/packs/nearby");
  const items = boxes.flatMap(box => box.items.map(item => `/api/packs/nearby/boxes/${box.id}/items/${item.id}`));
  const files = await Promise.all(items.map(async item => ({ slot, file: (await app.call("POST", item)).file })));
  await Promise.all(items.map(item => app.call("DELETE", item)));
  return files;
}

async function phone(app) {
  const pack = "mobile-companion";
  const on = await open(app, pack);
  const url = await link(app, await app.run(pack, "pair", { name: "내 휴대폰" }));
  const { context, close } = await device(on);
  try {
    const page = context.pages()[0];
    const verified = await finger(page);
    const press = async (id, done) => {
      await page.click(`#${id}`);
      await page.waitForFunction(text => document.body.innerText.includes(text), done, { timeout: 10_000 });
    };
    await page.goto(url);
    await page.evaluate(() => navigator.serviceWorker.ready);
    await press("pair", "연결했어요");
    assert(!page.url().includes("secret"), "the secret stays in the address");

    await context.setOffline(true);
    await page.reload();
    await page.fill("#note", "우유 사기");
    await press("keep", "기다리는 메모 1개");
    await press("speak", "멈추고 담기");
    await page.waitForTimeout(1200);
    await press("speak", "기다리는 메모 2개");
    await page.setInputFiles("#photo", { name: "a.jpg", mimeType: "image/jpeg", buffer: jpeg });
    await page.waitForFunction(() => document.querySelectorAll("#waiting li").length === 3);
    await press("send", "컴퓨터에 닿지 않아요");
    if (process.env.LATTICE_SHOTS) await page.screenshot({ path: path.join(process.env.LATTICE_SHOTS, "phone.png") });

    await context.setOffline(false);
    await press("send", "보냈어요");
    await page.fill("#note", "둘째");
    await press("keep", "기다리는 메모 1개");
    await verified(false);
    await press("send", "확인하지 않았어요");
    assert.equal(await page.locator("#waiting li").count(), 1);
    await verified(true);
    await press("send", "보냈어요");

    const got = await app.run(pack, "receive", {}, await take(app, "memos"));
    const kinds = got.output.memos.map(memo => [memo.kind, memo.text]);
    assert.deepEqual(kinds, [["text", "우유 사기"], ["voice", null], ["photo", null], ["text", "둘째"]]);
    assert.deepEqual(got.output.refused, []);
    assert.equal((await app.file(got.run, 0)).toString(), "우유 사기");
    assert.equal((await app.file(got.run, 1)).readUInt32BE(0), 0x1a45dfa3, "the recording is not WebM");
    assert.deepEqual(await app.file(got.run, 2), jpeg);

    await page.fill("#note", "잃어버린 뒤");
    await press("keep", "기다리는 메모 1개");
    const [{ device: id }] = (await app.run(pack, "phones")).output.phones;
    await app.run(pack, "revoke", { device: id });
    await press("send", "보냈어요");
    const late = (await app.run(pack, "receive", {}, await take(app, "memos"))).output;
    assert.equal(late.memos.length, 0);
    assert.equal(late.refused.length, 1);
    return "paired, wrote without a connection, sent after a fingerprint, read once, cut off";
  } finally {
    await close();
  }
}


const seenAt = index => {
  const { view, projection } = camera();
  const [x, y, , w] = apply(multiply(projection, view), position(index));
  return [(x / w + 1) / 2 * innerWidth, (1 - y / w) / 2 * innerHeight];
};

async function headset(page) {
  await page.waitForFunction(() => !document.querySelector("#enter").hidden);
  await page.click("#enter");
  await page.waitForFunction(() => state.session);
  await page.waitForTimeout(500);
  const wanted = await page.evaluate(() => {
    const { right } = xrDevice.controllers;
    const spot = apply(state.model, position(0)).slice(0, 3);
    right.position.set(0.1, 1.2, 0);
    const way = spot.map((part, axis) => part - [0.1, 1.2, 0][axis]);
    const long = Math.hypot(...way);
    const [x, y, z] = way.map(part => part / long);
    const turn = [y, -x, 0, 1 - z];
    const size = Math.hypot(...turn);
    right.quaternion.set(...turn.map(part => part / size));
    return along([0.1, 1.2, 0], [x, y, z]);
  });
  await page.waitForTimeout(300);
  await page.evaluate(() => xrDevice.controllers.right.updateButtonValue("trigger", 1));
  await page.waitForTimeout(200);
  await page.evaluate(() => xrDevice.controllers.right.updateButtonValue("trigger", 0));
  await page.waitForFunction(index => state.chosen === index, wanted, { timeout: 5_000 });
  if (process.env.LATTICE_SHOTS) await page.screenshot({ path: path.join(process.env.LATTICE_SHOTS, "headset.png") });
  await page.evaluate(() => state.session.end());
  await page.waitForFunction(() => !state.session);
}

async function spatial(app) {
  const pack = "webxr-spatial";
  const paragraph = (name, at) => `## ${name} ${at}\n\n${`Orchard ${name} number ${at} holds trees of its own. `.repeat(12)}\n\n`;
  for (const name of ["apples", "pears", "plums"]) {
    await app.upload(`orchard-${name}.md`, Array.from({ length: 8 }, (_, at) => paragraph(name, at)).join(""));
  }
  const on = await open(app, pack);
  const shared = await app.run(pack, "share", { query: "orchard", nodes: 60 });
  const url = await link(app, shared);
  const [one, other] = [await device(on), await device(on)];
  try {
    const errors = [];
    const pages = [one, other].map(({ context }) => context.pages()[0]);
    for (const page of pages) {
      page.on("pageerror", error => errors.push(error.message));
      if (process.env.LATTICE_XR) {
        await page.addInitScript({ path: process.env.LATTICE_XR });
        await page.addInitScript(() => {
          globalThis.xrDevice = new IWER.XRDevice(IWER.metaQuest3);
          xrDevice.installRuntime({ forceInstall: true });
        });
      }
      await page.goto(url);
      await page.waitForFunction(count => document.querySelector("#state").innerText.includes(`${count}개`), shared.output.nodes, { timeout: 10_000 });
    }
    const [page, friend] = pages;
    assert.equal(await page.evaluate(() => painter.dotShape.count), shared.output.nodes);
    await page.waitForFunction(() => line.readyState === 1);
    await friend.waitForFunction(() => line.readyState === 1);
    await page.selectOption("#find", "0");
    await friend.waitForFunction(() => [...state.others.values()].some(one => one.at.join() === position(0).join()), null, { timeout: 5_000 });
    assert.match(await page.innerText("#chosen"), /·/);
    if (process.env.LATTICE_SHOTS) await page.screenshot({ path: path.join(process.env.LATTICE_SHOTS, "spatial.png") });
    await page.selectOption("#find", "");
    const [x, y] = await page.evaluate(seenAt, 1);
    await page.mouse.click(x, y);
    await page.waitForFunction(() => state.chosen !== null);
    if (process.env.LATTICE_XR) await headset(page);

    await page.click("#trial");
    const { questions } = shared.output;
    for (let at = 0; at < questions; at += 1) {
      await page.waitForFunction(now => state.trial?.at === now, at);
      await page.mouse.click(...await page.evaluate(seenAt, await page.evaluate(() => state.scene.questions[state.trial.at].answer)));
    }
    await page.waitForFunction(() => document.querySelector("#state").innerText.includes("고마워요"));
    const result = (await app.run(pack, "compare", {}, await take(app, "answers"))).output;
    assert.equal(result.sittings, 1);
    assert.equal(result.refused, 0);
    assert.equal(result.space.answers + result.plane.answers, questions);
    assert.equal(result.verdict, "too_few");
    assert.equal((await app.run(pack, "end")).output.ended, 1);
    assert.deepEqual(errors, []);
    return `${shared.output.nodes} items on two devices, one saw where the other pointed${process.env.LATTICE_XR ? ", chosen with a controller" : ""}, ${questions} answers compared`;
  } finally {
    await one.close();
    await other.close();
  }
}

const all = { "mobile-companion": phone, "webxr-spatial": spatial };
const only = process.argv.slice(2);
const app = await startApp(root);
try {
  for (const [id, scenario] of Object.entries(all)) {
    if (!only.length || only.includes(id)) console.log(`ok     ${id}: ${await scenario(app)}`);
  }
} catch (error) {
  console.error(error, app.log().slice(-2000));
  process.exitCode = 1;
} finally {
  await app.stop();
}
