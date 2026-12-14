import { defineConfig } from "vite";
import { sveltekit } from "@sveltejs/kit/vite";
// @ts-expect-error type error without @types/node package
import process from "node:process";
import pkg from "./package.json" with { type: "json" };
const host = process.env.TAURI_DEV_HOST;

// https://vite.dev/config/
export default defineConfig(() => ({
  plugins: [sveltekit()],

  // Error reports (D39): the UI's Sentry project, built in like Rust's
  // `ENCORE_SENTRY_DSN`. Empty without it, and nothing is sent.
  define: {
    __ENCORE_SENTRY_DSN__: JSON.stringify(process.env.ENCORE_SENTRY_FRONTEND_DSN ?? ""),
    __ENCORE_VERSION__: JSON.stringify(pkg.version),
  },
  // With reports built in, hidden source maps for Sentry: written beside
  // the files but not referenced from them. release.yml uploads them and
  // takes them out of build/ before Tauri embeds it (D39).
  build: {
    sourcemap: process.env.ENCORE_SENTRY_FRONTEND_DSN ? /** @type {const} */ ("hidden") : false,
  },

  // Vite options tailored for Tauri development and only applied in `tauri dev` or `tauri build`
  //
  // 1. prevent Vite from obscuring rust errors
  clearScreen: false,
  // 2. tauri expects a fixed port, fail if that port is not available
  server: {
    port: 1420,
    strictPort: true,
    host: host || "127.0.0.1",
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      // 3. tell Vite to ignore watching `src-tauri`
      ignored: ["**/src-tauri/**"],
    },
  },
}));
