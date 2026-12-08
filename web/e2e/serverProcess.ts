// Starting a copy of the server binary of a worker's own, on a port of its own, for the fixtures that need a server
// set up differently from the suite's main one (closedServer.ts, proxyServer.ts).
import { spawn, type ChildProcess, type ChildProcessByStdio } from "node:child_process";
import { existsSync } from "node:fs";
import { createServer } from "node:net";
import { createInterface } from "node:readline";
import { resolve } from "node:path";
import type { Readable } from "node:stream";
import { fileURLToPath } from "node:url";

/** The server binary `npm run e2e`'s web server has built by the time a worker starts (cargo's target directory). */
const REPOSITORY_ROOT = fileURLToPath(new URL("../..", import.meta.url));
export const BINARY = resolve(REPOSITORY_ROOT, process.env.CARGO_TARGET_DIR ?? "target", "debug", "upheap-server");

/** How many ports a server is tried on before the fixture gives up. */
const ATTEMPTS = 3;

export type Server = {
  /** Where the server listens, such as `http://127.0.0.1:41234`. */
  baseURL: string;
  process: ChildProcess;
};

/** A port nothing listens on at the moment it is asked, picked by the OS. */
export function findFreePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const probe = createServer();
    probe.once("error", reject);
    probe.listen(0, "127.0.0.1", () => {
      const address = probe.address();
      const port = typeof address === "object" && address ? address.port : 0;
      probe.close(() => resolve(port));
    });
  });
}

/**
 * Starts the binary with `env(baseURL)` on a port from `pickPort`, and resolves once that process listens and is
 * ready. Fails, saying so, when the binary is missing.
 *
 * The port is free when picked, but the server binds it only after its migrations, seconds later, and another worker's
 * server can take it first. Then `/readyz` on the port answers from that other server, which is why readiness is the
 * process's own `listening` log line, which no other process writes to our pipe. A server that couldn't bind its port
 * exits, and is started again on another one.
 */
export async function startServer(
  env: (baseURL: string) => NodeJS.ProcessEnv,
  pickPort: () => Promise<number> = findFreePort,
): Promise<Server> {
  if (!existsSync(BINARY)) {
    throw new Error(`${BINARY} is missing. The suite's web server builds it: run the tests with \`npm run e2e\`.`);
  }
  for (let attempt = 1; ; attempt++) {
    const baseURL = `http://127.0.0.1:${await pickPort()}`;
    const server = spawn(BINARY, [], {
      stdio: ["ignore", "pipe", "pipe"],
      // JSON at info for the server's own events only, so the `listening` line can be read and little else is written.
      env: { ...env(baseURL), LOG_FORMAT: "json", RUST_LOG: "warn,upheap_server=info" },
    });
    const outcome = await listening(server);
    if (outcome === "listening") {
      await waitUntilReady(baseURL, server);
      return { baseURL, process: server };
    }
    if (outcome !== "port taken" || attempt === ATTEMPTS) {
      throw new Error(`the server at ${baseURL} exited before it listened (${outcome})`);
    }
  }
}

/**
 * Resolves `"listening"` when `server` logs that it listens, `"port taken"` when it exits because it couldn't bind, or
 * the exit code when it exits for another reason. Its stderr is passed on to the worker's, and its stdout is read to
 * the end, so the pipe never fills.
 */
function listening(
  server: ChildProcessByStdio<null, Readable, Readable>,
): Promise<"listening" | "port taken" | string> {
  let stderr = "";
  server.stderr.on("data", (chunk: Buffer) => {
    stderr += chunk.toString();
    process.stderr.write(chunk);
  });
  return new Promise((resolve) => {
    const lines = createInterface({ input: server.stdout });
    lines.on("line", (line) => {
      if (isListening(line)) resolve("listening");
    });
    // "close", not "exit": it comes once stderr has been read to its end, so the message below can't be missed.
    server.once("close", (code, signal) => {
      // The message the server's startup gives when it can't bind `BIND_ADDR` (crates/server/src/main.rs).
      resolve(stderr.includes("can't listen on") ? "port taken" : `exit ${code ?? signal}`);
    });
  });
}

function isListening(line: string): boolean {
  try {
    const event: unknown = JSON.parse(line);
    return typeof event === "object" && event !== null && "message" in event && event.message === "listening";
  } catch {
    return false;
  }
}

/** Waits until `/readyz` answers, which, once the process listens on the port, can only be this server. */
async function waitUntilReady(baseURL: string, server: ChildProcess) {
  for (let attempt = 0; attempt < 300; attempt++) {
    if (server.exitCode !== null || server.signalCode !== null) {
      throw new Error(`the server at ${baseURL} exited before it was ready`);
    }
    try {
      if ((await fetch(`${baseURL}/readyz`)).ok) return;
    } catch {
      // Not answering yet.
    }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  throw new Error(`the server at ${baseURL} wasn't ready after 30 s`);
}

/** Stops `server` and waits until it has exited. */
export async function stopServer(server: Server) {
  const child = server.process;
  if (child.exitCode !== null || child.signalCode !== null) return;
  const exited = new Promise((resolve) => child.once("exit", resolve));
  child.kill("SIGTERM");
  await exited;
}
