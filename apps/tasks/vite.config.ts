import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import { daemonBridge } from "../shared/daemon-bridge";

export default defineConfig({
  plugins: [react(), daemonBridge()],
  clearScreen: false,
  server: { port: 1421, strictPort: true, host: "127.0.0.1", fs: { allow: [".."] } },
  build: { target: "es2022" },
});
