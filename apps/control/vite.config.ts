import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";
import http from "node:http";
import os from "node:os";
import path from "node:path";

// In the desktop app the page reaches the daemon through Tauri commands.
// Under `pnpm dev` in a plain browser there is no Tauri, so the dev server
// forwards /daemon/* to the daemon's Unix socket instead. Development only.
function daemonBridge(): Plugin {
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
        const upstream = http.request({ socketPath, path: req.url, method: req.method, headers: { host: "wheelhoused" } }, (r) => {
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

export default defineConfig({
  plugins: [react(), daemonBridge()],
  clearScreen: false,
  server: { port: 1420, strictPort: true, host: "127.0.0.1" },
  build: { target: "es2022" },
});
