const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

const name = "ai.lattice.discovery";

function install(id, home = os.homedir(), platform = process.platform) {
  if (!/^[a-p]{32}$/.test(id || "")) throw new Error("Supply the Chrome extension ID");
  const config = { darwin: "Library/Application Support/Google/Chrome", linux: ".config/google-chrome" }[platform];
  if (!config || /\s/.test(process.execPath)) throw new Error("Automatic registration needs Chrome on macOS or Linux and a Node path without spaces");
  const dir = path.join(home, config, "NativeMessagingHosts");
  const host = path.join(dir, name);
  fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
  fs.writeFileSync(host, `#!${process.execPath}\nrequire(${JSON.stringify(__filename)}).serve(${JSON.stringify(id)});\n`, { mode: 0o700 });
  fs.writeFileSync(host + ".json", JSON.stringify({
    name, description: "Lattice AI local discovery", path: host, type: "stdio",
    allowed_origins: [`chrome-extension://${id}/`],
  }), { mode: 0o600 });
}

function discover(file) {
  const record = JSON.parse(fs.readFileSync(file, "utf8"));
  const { port, token, origin } = record;
  if (record.schema !== "lattice.host.v1" || !Number.isInteger(port) || port < 1 || port > 65535 ||
      origin !== `http://127.0.0.1:${port}` || typeof token !== "string" || !token.trim()) return null;
  return { port, token };
}

function serve(id) {
  if (process.argv[2] !== `chrome-extension://${id}/`) return;
  let data = Buffer.alloc(0);
  process.stdin.on("data", (chunk) => {
    data = Buffer.concat([data, chunk]);
    if (data.length < 4) return;
    const size = data.readUInt32LE();
    if (size > 1024) return process.stdin.destroy();
    if (data.length < size + 4) return;
    process.stdin.destroy();
    let response = null;
    try {
      if (JSON.parse(data.subarray(4, size + 4)).action === "discover") {
        response = discover(process.env.LATTICEAI_HOST_DISCOVERY || path.join(os.homedir(), ".ltcai", "host.json"));
      }
    } catch {
      response = null;
    }
    const body = Buffer.from(JSON.stringify(response));
    const header = Buffer.alloc(4);
    header.writeUInt32LE(body.length);
    process.stdout.write(Buffer.concat([header, body]));
  });
}

module.exports = { install, serve, discover };
