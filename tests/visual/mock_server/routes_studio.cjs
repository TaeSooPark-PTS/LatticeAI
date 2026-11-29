const { createHash } = require("node:crypto");

const { graphNodes } = require("./fixtures.cjs");
const { json } = require("./http.cjs");

const liveRuns = new Map();
let runSequence = 0;
const membership = graphNodes.slice(0, 4).map(({ id }) => id);
const community = {
  community_id: "community-retrieval",
  level: 0,
  parent_id: null,
  title: "Retrieval Core",
  summary: "Local knowledge retrieval and indexing",
  member_count: membership.length,
  member_ids: membership,
  modularity_gain: 0.42,
  bridge_ids: [],
  centroid: { x: 0, y: 0, z: 0 },
  top_terms: ["retrieval", "indexing"],
  node_types: { Concept: membership.length },
};

function readBody(req, res, handle) {
  let raw = "";
  req.on("data", (chunk) => { raw += chunk; });
  req.on("end", () => {
    let body;
    try {
      body = JSON.parse(raw || "{}");
    } catch {
      return json(res, { detail: "Invalid JSON" }, 400);
    }
    handle(body);
  });
  return true;
}

function eventStream(res, snapshot, update) {
  res.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-cache" });
  res.write(`event: snapshot\ndata: ${JSON.stringify(snapshot)}\n\n`);
  if (update) res.write(`event: ${update.event}\ndata: ${JSON.stringify(update)}\n\n`);
  const keepAlive = setInterval(() => res.write(": keep-alive\n\n"), 1000);
  res.on("close", () => clearInterval(keepAlive));
  return true;
}

function handleStudio({ req, res, url, pathname }) {
  if (pathname === "/api/brain/communities" && req.method === "GET") {
    const level = Number(url.searchParams.get("level") || 0);
    return json(res, {
      workspace_id: "personal", level, communities: level === 0 ? [community] : [],
      modularity: 0.42, node_count: graphNodes.length, edge_count: 0, level_counts: { 0: 1 },
      computed_at: "2026-06-06T12:00:00Z", shared_scope: false, algorithm: "leiden", persisted: null,
    });
  }
  if (pathname === "/api/search/global" && req.method === "POST") {
    return readBody(req, res, ({ query, level = 0 }) => json(res, {
      query, level, answer: "Local indexes ground retrieval in workspace evidence.", abstained: false,
      community_partials: [], citations: [{ node_id: membership[0], title: community.title, community_id: community.community_id, snippet: community.summary }],
      grounding: { should_abstain: false, abstention_reason: null, claim_support_ratio: 1, query_alignment_score: 1, citation_precision: 1, citation_recall: 1 },
      fallbacks: ["deterministic_synthesis"], communities_considered: 1, synthesis: "deterministic",
    }));
  }
  if (pathname === "/agents/api/multi-agent/runs" && req.method === "GET") {
    return json(res, { runs: [...liveRuns.values()].reverse() });
  }
  if (pathname === "/agents/api/multi-agent/run" && req.method === "POST") {
    return readBody(req, res, ({ goal, roles = [] }) => {
      const run_id = `ma-visual-${++runSequence}`;
      const run = {
        run_id, goal, workspace_id: "personal", status: "running",
        roles: roles.map((role) => ({ role, status: "running", summary: null, error: null, tool_calls: 0 })),
        blackboard: [], conflicts: [], review_reason: null, final_answer: null, loop_traces: {}, metrics: {},
      };
      liveRuns.set(run_id, run);
      return json(res, { run_id, run }, 202);
    });
  }
  const agentRun = /^\/agents\/api\/multi-agent\/runs\/([^/]+)(?:\/(events|stop))?$/.exec(pathname);
  if (agentRun) {
    const run = liveRuns.get(agentRun[1]);
    if (!run) return json(res, { detail: "Run not found" }, 404);
    if (agentRun[2] === "stop" && req.method === "POST") {
      run.status = "cancelled";
      return json(res, { stopped: true, run_id: run.run_id, run });
    }
    if (agentRun[2] === "events" && req.method === "GET") {
      const artifact = {
        artifact_id: `${run.run_id}:research`, version: 1, author_role: "researcher", kind: "research",
        content: { summary: "Compared local index strategies." }, provenance_sources: [],
      };
      return eventStream(res, run, {
        event: "blackboard_artifact", run_id: run.run_id, artifact, run: { ...run, blackboard: [artifact] },
      });
    }
    if (!agentRun[2] && req.method === "GET") return json(res, { run });
  }
  const workflow = /^\/workflows\/api\/runs\/([^/]+)\/stream$/.exec(pathname);
  if (workflow && req.method === "GET") {
    return eventStream(res, { id: workflow[1], workflow_id: "wf-agent-review", status: "running" });
  }
  if (/^\/mcp\/servers\/[^/]+\/discover$/.test(pathname) && req.method === "POST") {
    return json(res, { status: "ok", server_id: pathname.split("/")[3], count: 0, tools: [] });
  }
  if (/^\/(?:api\/)?realtime\/ws$/.test(pathname) && req.method === "GET") {
    return json(res, { detail: "WebSocket upgrade required" }, 426);
  }
  if (pathname === "/host/metrics" && req.method === "GET") {
    res.writeHead(200, {
      "content-type": "text/plain; version=0.0.4; charset=utf-8",
      "cache-control": "no-store",
      "x-request-id": req.headers["x-request-id"] || "visual-request",
    });
    res.end("# TYPE lattice_worker_running gauge\nlattice_worker_running 0\n");
    return true;
  }
  return false;
}

function upgradeRealtime(req, socket) {
  const url = new URL(req.url, "http://localhost");
  const key = req.headers["sec-websocket-key"];
  if (!/^\/(?:api\/)?realtime\/ws$/.test(url.pathname) || typeof key !== "string") {
    socket.end("HTTP/1.1 404 Not Found\r\nConnection: close\r\n\r\n");
    return;
  }
  const accept = createHash("sha1").update(`${key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`).digest("base64");
  socket.write(`HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\n\r\n`);
  const cursor = req.headers["last-event-id"] || url.searchParams.get("last_event_id") || "0";
  if (Number(String(cursor).replace(/^rt:/, "")) < 1) {
    const event = Buffer.from(JSON.stringify({ id: "rt:1", seq: 1, type: "graph_updated", workspace_id: "personal" }));
    socket.write(Buffer.concat([Buffer.from([0x81, event.length]), event]));
  }
  socket.on("error", () => socket.destroy());
  socket.on("end", () => socket.end());
  socket.on("data", (frame) => {
    if ((frame[0] & 0x0f) === 0x08) socket.end(Buffer.from([0x88, 0]));
  });
}

module.exports = { handleStudio, upgradeRealtime };
