import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

const pkg = JSON.parse(
  readFileSync(fileURLToPath(new URL("./package.json", import.meta.url)), "utf8"),
) as { version: string };

const backend = process.env.AXO_BACKEND ?? "http://127.0.0.1:12000";
const port = Number(process.env.AXO_WEB_PORT ?? 12001);

const proxy = {
  "/health": { target: backend, changeOrigin: true },
  "/api": { target: backend, changeOrigin: true },
  "/v1": { target: backend, changeOrigin: true },
} as const;

export default defineConfig({
  plugins: [react()],
  define: {
    "import.meta.env.VITE_AXO_VERSION": JSON.stringify(pkg.version),
  },
  server: {
    port,
    strictPort: true,
    host: "0.0.0.0",
    allowedHosts: [".prod-runtime.all-hands.dev", "localhost", "127.0.0.1"],
    proxy,
  },
  preview: {
    port,
    strictPort: true,
    host: "0.0.0.0",
    allowedHosts: [".prod-runtime.all-hands.dev", "localhost", "127.0.0.1"],
    proxy,
  },
  build: {
    chunkSizeWarningLimit: 700,
    rollupOptions: {
      input: {
        main: fileURLToPath(new URL("./index.html", import.meta.url)),
        overlay: fileURLToPath(new URL("./overlay.html", import.meta.url)),
      },
    },
  },
});
