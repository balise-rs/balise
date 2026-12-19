import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// `balise dev` runs `pnpm dev` and serves it through the app, on the app's port: the page
// and the API on one origin. Vite listens on the port `balise dev` gives it, and says only
// what goes wrong: errors also show on the page.
export default defineConfig({
  plugins: [react()],
  resolve: {
    alias: { "@": fileURLToPath(new URL("./src", import.meta.url)) },
  },
  server: {
    host: "127.0.0.1",
    port: Number(process.env.BALISE_DEV_FRONT_PORT ?? 5173),
    strictPort: true,
    // A script that rewrites a file empties it, then writes it: the watcher reports the file
    // once its size stops changing, so the page never keeps the empty version.
    watch: { awaitWriteFinish: { stabilityThreshold: 100, pollInterval: 25 } },
  },
  clearScreen: false,
  logLevel: "warn",
});
