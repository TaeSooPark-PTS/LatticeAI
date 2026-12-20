const { createHash } = require("node:crypto");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const { json, repoRoot, text } = require("./http.cjs");

const bookmarks = new Map();
const jobs = new Map();
let sequence = 0;
const blender = {
  state: "disabled", available: true, enabled: false, approved: false,
  version: "5.3.1", sandbox_enforced: true, binary_sha256: "ab".repeat(32),
};

function artifact(format) {
  return format === "glb"
    ? readFileSync(join(repoRoot, "frontend/src/assets/spatial/brain-core.glb"))
    : Buffer.from("BLENDER visual fixture");
}

function complete(job) {
  job.status = "completed";
  job.progress = 100;
  job.sha256 = createHash("sha256").update(artifact(job.format)).digest("hex");
  delete job.approval_token;
  return job;
}

module.exports = function spatial(req, res, pathname, withBody) {
  if (pathname === "/models/fit") return withBody(req, body => json(res, {
    plan: { context_tokens: 32768 },
    engine: { kind: "llamacpp" },
    selection: { model_id: body.model_id, context_cap_tokens: 1048576 },
    speculative: { engine_supports_dflash2: true, drafter_available: true },
    multimodal: { status: "ready" },
    memory: { weights_bytes: 17179869184, drafter_bytes: 1073741824, kv_bytes: 2147483648, headroom_bytes: 4294967296 },
  }));
  const [, , , resource, id, action] = pathname.split("/");
  if (resource === "capabilities") return json(res, {
    glb: true, blender, limits: { max_nodes: 500, max_edges: 1500, timeout_s: 120, max_artifact_bytes: 67108864 },
  });
  if (resource === "blender") return withBody(req, body => {
    if (body.binary_sha256 !== blender.binary_sha256) return json(res, {}, 409);
    blender.enabled = body.enabled;
    blender.approved = true;
    blender.state = body.enabled ? "ready" : "disabled";
    return json(res, blender);
  });
  if (resource === "bookmarks") {
    if (req.method === "PATCH" && !bookmarks.has(id)) return json(res, {}, 404);
    if (req.method === "GET") return json(res, { bookmarks: Array.from(bookmarks.values()) });
    if (req.method === "DELETE") return json(res, { deleted: bookmarks.delete(id) }, 204);
    return withBody(req, body => {
      const item = { ...bookmarks.get(id), ...body, id: id || String(++sequence) };
      bookmarks.set(item.id, item);
      return json(res, item, id ? 200 : 201);
    });
  }
  if (resource === "exports") {
    if (!id) return withBody(req, body => {
      const job = { ...body, job_id: String(++sequence), status: "waiting_approval", approval_token: "visual-token", progress: 0 };
      jobs.set(job.job_id, job);
      return body.format === "glb" ? json(res, complete(job), 201) : json(res, job, 202);
    });
    const job = jobs.get(id);
    if (!job) return json(res, {}, 404);
    if (req.method === "DELETE") return json(res, { deleted: jobs.delete(id) }, 204);
    if (action === "approval") return withBody(req, body => {
      if (!job.approval_token || body.token !== job.approval_token) return json(res, {}, 403);
      if (typeof body.approve !== "boolean") return json(res, {}, 400);
      delete job.approval_token;
      job.status = body.approve ? "queued" : "cancelled";
      return json(res, job, body.approve ? 202 : 200);
    });
    if (job.status === "queued") complete(job);
    if (action === "events") {
      return text(res, "event: spatial_export\ndata: " + JSON.stringify(job) + "\n\n", "text/event-stream");
    }
    if (action === "download" && job.sha256) {
      res.writeHead(200, { "content-type": "application/octet-stream" });
      res.end(artifact(job.format));
      return true;
    }
    return json(res, job);
  }
  return false;
};
