import { fileURLToPath } from "node:url";

import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig, type ProxyOptions } from "vite";

// In development the API server runs separately; the dev server forwards API calls to it. `API_PROXY_TARGET` may name
// a deployed server (`https://…`), to try local web changes against its data.
const apiTarget = process.env.API_PROXY_TARGET ?? "http://localhost:8137";

const api: ProxyOptions = {
  target: apiTarget,
  // A deployed server sits behind a proxy that routes by host name, so the request names the target's host.
  changeOrigin: true,
  // An https server marks its session cookie `Secure`, which not every browser keeps for http://localhost.
  configure: (proxy) => {
    proxy.on("proxyRes", (response) => {
      const cookies = response.headers["set-cookie"];
      if (cookies) response.headers["set-cookie"] = cookies.map((cookie) => cookie.replace(/; Secure/i, ""));
    });
  },
};

export default defineConfig({
  plugins: [react(), tailwindcss()],
  build: {
    // The page Mermaid draws in is an entry of its own, so its code stays out of the app's.
    rollupOptions: {
      input: {
        main: fileURLToPath(new URL("index.html", import.meta.url)),
        mermaid: fileURLToPath(new URL("mermaid-frame.html", import.meta.url)),
      },
      // Longer hashes than Vite's 8, so no script has a name an earlier build served. Those were cached for a year
      // without `Access-Control-Allow-Origin`, and Chromium answers the frame's CORS request from that copy and blocks
      // it. Change the length again if the server ever drops the header from `/assets/`.
      output: {
        entryFileNames: "assets/[name]-[hash:12].js",
        chunkFileNames: "assets/[name]-[hash:12].js",
      },
    },
  },
  // In development the frame's module script is refused: the sandboxed frame loads it with CORS from an opaque origin
  // (`Origin: null`), which the dev server doesn't allow, so diagrams show as code. A built app serves it.
  server: {
    proxy: { "/api": api, "/healthz": api, "/readyz": api },
  },
});
