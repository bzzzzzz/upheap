import { fileURLToPath } from "node:url";

import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig, type Plugin, type ProxyOptions } from "vite";

// In development the API server runs separately; the dev server forwards API calls to it. `API_PROXY_TARGET` may name
// a deployed server (`https://…`), to try local web changes against its data.
const apiTarget = process.env.API_PROXY_TARGET ?? "http://localhost:8137";

const api: ProxyOptions = {
  target: apiTarget,
  // A deployed server sits behind a proxy that routes by host name, so the request names the target's host.
  changeOrigin: true,
  // An https server marks its cookies `Secure`, which not every browser keeps for http://localhost, and names them
  // `__Host-…`, which a browser refuses without `Secure`. So the browser gets them unprefixed and without `Secure`,
  // and the server gets its names back.
  configure: (proxy) => {
    proxy.on("proxyRes", (response) => {
      const cookies = response.headers["set-cookie"];
      if (cookies) {
        response.headers["set-cookie"] = cookies.map((cookie) =>
          cookie.replace(/^__Host-/, "").replace(/; Secure/i, ""),
        );
      }
    });
    if (apiTarget.startsWith("https://")) {
      proxy.on("proxyReq", (request) => {
        const cookie = request.getHeader("cookie");
        if (typeof cookie === "string") {
          request.setHeader("cookie", cookie.replace(/(^|; )(heap_session|upheap_oidc)=/g, "$1__Host-$2="));
        }
      });
    }
  },
};

const frameScript = '<script type="module" src="/src/mermaidFrame.ts"></script>';

// The page Mermaid draws in is a sandboxed frame with an opaque origin, so it loads its scripts with CORS and
// `Origin: null`, which the dev server refuses. Allowing `null` outright would let a sandboxed frame on any site read
// the dev server while it runs, so this allows it only when the `Referer` is the dev server itself, a header no other
// site can set. Chromium sends no `Referer` for a frame page's `<script src>`, but does for a module it imports, so in
// development the page imports its script from an inline module. Vite's client goes from it too: it would be refused
// the same way, and the frame has nothing to reload. A built app serves the page as it is.
function mermaidFrameInDev(): Plugin {
  return {
    name: "mermaid-frame-in-dev",
    apply: "serve",
    configureServer(server) {
      server.middlewares.use((request, response, next) => {
        const { origin, referer, host } = request.headers;
        if (origin === "null" && referer !== undefined && URL.parse(referer)?.host === host) {
          response.setHeader("Access-Control-Allow-Origin", "null");
        }
        next();
      });
    },
    transformIndexHtml: {
      // After Vite has added its client to the page.
      order: "post",
      handler(html, { path }) {
        if (path !== "/mermaid-frame.html") return html;
        if (!html.includes(frameScript)) throw new Error("mermaid-frame.html no longer loads its script as expected");
        return html
          .replace(frameScript, '<script type="module">import "/src/mermaidFrame.ts";</script>')
          .replace('<script type="module" src="/@vite/client"></script>', "");
      },
    },
  };
}

export default defineConfig({
  plugins: [react(), tailwindcss(), mermaidFrameInDev()],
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
  server: {
    proxy: { "/api": api, "/healthz": api, "/readyz": api },
  },
});
