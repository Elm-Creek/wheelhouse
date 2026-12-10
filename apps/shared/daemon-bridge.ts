import type { Plugin } from "vite";
import http from "node:http";
import os from "node:os";
import path from "node:path";

// Development only: forward /daemon/* from the dev server to the daemon's
// Unix socket, so the interface runs in a plain browser.
export function daemonBridge(): Plugin {
  const home =
    process.env.WHEELHOUSE_HOME ??
    (process.platform === "darwin"
      ? path.join(os.homedir(), "Library/Application Support/wheelhouse")
      : path.join(process.env.XDG_DATA_HOME ?? path.join(os.homedir(), ".local/share"), "wheelhouse"));
  const socketPath = path.join(home, "wheelhoused.sock");
  return {
    name: "wheelhouse-daemon-bridge",
    configureServer(server) {
      server.middlewares.use("/daemon", (req, res) => {
        const upstream = http.request({ socketPath, path: req.url, method: req.method, headers: { host: "wheelhoused", "content-type": "application/json" } }, (r) => {
          res.writeHead(r.statusCode ?? 502, { "content-type": "application/json" });
          r.pipe(res);
        });
        upstream.on("error", () => {
          res.writeHead(503, { "content-type": "application/json" });
          res.end(JSON.stringify({ error: "the Wheelhouse daemon is not running" }));
        });
        req.pipe(upstream);
      });
    },
  };
}
