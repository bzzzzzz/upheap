// A server behind a sign-on proxy (docs/operator/sign-in.md, Behind a sign-on proxy), with a fake issuer that signs the
// ID tokens a proxy would forward. The suite's main server signs people in with a session cookie and has no proxy,
// so a spec of proxy mode needs a server of its own.
import { generateKeyPairSync, sign } from "node:crypto";
import { mkdtemp, rm } from "node:fs/promises";
import { createServer, type Server as HttpServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { test as base } from "./csp";
import { findFreePort, startServer, stopServer, type Server } from "./serverProcess";

/** The header the proxy forwards the ID token in. */
export const PROXY_HEADER = "X-AUTHN-ID-TOKEN";

/** What the issuer's sign-out page says, which the server's `UPHEAP_PROXY_AUTH_LOGOUT_URL` leads to. */
export const SIGNED_OUT_PAGE = "Signed out";

const AUDIENCE = "upheap-e2e";
const KEY_ID = "e2e-key";

export type ProxyServer = {
  /** Where the server listens, such as `http://127.0.0.1:41234`. */
  baseURL: string;
  /** An ID token the issuer signed, as the proxy forwards it: `claims` over a valid default, one hour long. */
  idToken: (claims: Record<string, unknown>) => string;
};

const base64url = (value: string | Buffer) => Buffer.from(value).toString("base64url");

/** A fake issuer on `port`: discovery, one signing key and a sign-out page. The issuer is `http://127.0.0.1:port/realm/`. */
function startIssuer(port: number): { server: HttpServer; issuer: string; idToken: ProxyServer["idToken"] } {
  const issuer = `http://127.0.0.1:${port}/realm/`;
  const { publicKey, privateKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
  const jwk = {
    ...publicKey.export({ format: "jwk" }),
    kid: KEY_ID,
    alg: "RS256",
    use: "sig",
  };
  const discovery = {
    issuer,
    authorization_endpoint: `${issuer}authorize`,
    jwks_uri: `${issuer}keys`,
    response_types_supported: ["code"],
    subject_types_supported: ["public"],
    id_token_signing_alg_values_supported: ["RS256"],
  };
  const server = createServer((request, response) => {
    const path = request.url ?? "";
    if (path === "/realm/.well-known/openid-configuration") {
      response.setHeader("content-type", "application/json").end(JSON.stringify(discovery));
    } else if (path === "/realm/keys") {
      response.setHeader("content-type", "application/json").end(JSON.stringify({ keys: [jwk] }));
    } else if (path === "/realm/logout") {
      response
        .setHeader("content-type", "text/html")
        .end(`<!doctype html><title>${SIGNED_OUT_PAGE}</title><p>${SIGNED_OUT_PAGE}</p>`);
    } else {
      response.statusCode = 404;
      response.end();
    }
  });
  const idToken = (claims: Record<string, unknown>) => {
    const now = Math.floor(Date.now() / 1000);
    const header = { alg: "RS256", typ: "JWT", kid: KEY_ID };
    const payload = {
      iss: issuer,
      aud: AUDIENCE,
      email_verified: true,
      groups: [],
      iat: now,
      exp: now + 3600,
      ...claims,
    };
    const signingInput = `${base64url(JSON.stringify(header))}.${base64url(JSON.stringify(payload))}`;
    const signature = sign("sha256", Buffer.from(signingInput), privateKey);
    return `${signingInput}.${base64url(signature)}`;
  };
  return { server, issuer, idToken };
}

/**
 * `proxyServer`, one per worker, started the first time a test asks for it: the real binary on a free port and a
 * SQLite file in the OS temp directory, deleted at the end, behind a sign-on proxy whose issuer is a fake in this
 * process. A test signs a browser in as the proxy does, with `context.setExtraHTTPHeaders({ [PROXY_HEADER]: token })`.
 *
 * The binary is the one the suite's web server built; without it the fixture fails and says so. Tests on it go to
 * absolute URLs, with a browser context of their own (`baseURL` in `browser.newContext`).
 */
export const test = base.extend<object, { proxyServer: ProxyServer }>({
  proxyServer: [
    // Playwright reads a fixture's needs from its destructured first argument, and this one needs none.
    // eslint-disable-next-line no-empty-pattern
    async ({}, use) => {
      // The issuer's port can be taken between the probe and the listen too, but the server's startup, which binds
      // seconds after its probe, is the window that loses; this one is a few milliseconds.
      const issuerPort = await findFreePort();
      const { server: issuerServer, issuer, idToken } = startIssuer(issuerPort);
      await new Promise<void>((resolve) => issuerServer.listen(issuerPort, "127.0.0.1", resolve));
      const directory = await mkdtemp(join(tmpdir(), "upheap-e2e-proxy-"));
      let server: Server | undefined;
      try {
        server = await startServer((baseURL) => {
          const url = new URL(baseURL);
          return {
            ...process.env,
            DATABASE_URL: `sqlite://${join(directory, "heap.db")}?mode=rwc`,
            BASE_URL: baseURL,
            BIND_ADDR: `${url.hostname}:${url.port}`,
            UPHEAP_PASSWORD_SIGN_IN: "false",
            UPHEAP_PROXY_AUTH_HEADER: PROXY_HEADER,
            UPHEAP_PROXY_AUTH_ISSUER: issuer,
            UPHEAP_PROXY_AUTH_AUDIENCE: AUDIENCE,
            UPHEAP_PROXY_AUTH_LOGOUT_URL: `${issuer}logout`,
          };
        });
        await use({ baseURL: server.baseURL, idToken });
      } finally {
        if (server) await stopServer(server);
        await new Promise((resolve) => issuerServer.close(resolve));
        await rm(directory, { recursive: true, force: true });
      }
    },
    { scope: "worker", timeout: 60_000 },
  ],
});
