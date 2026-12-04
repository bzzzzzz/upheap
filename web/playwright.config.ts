// End-to-end tests of the golden paths (architecture.md, Testing §5), at each width, against the real
// server binary with the built web app embedded. The server runs on a fresh in-memory SQLite database, and each
// test registers its own account, so tests share nothing and run in parallel.
import { defineConfig } from "@playwright/test";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { projects } from "./e2e/projects";

const port = 8139;
const baseURL = `http://127.0.0.1:${port}`;

/** The server binary CI's job has built, with the web app already in it (cargo's target directory). */
const REPOSITORY_ROOT = fileURLToPath(new URL("..", import.meta.url));
const BINARY = resolve(REPOSITORY_ROOT, process.env.CARGO_TARGET_DIR ?? "target", "debug", "upheap-server");

export default defineConfig({
  testDir: "e2e",
  fullyParallel: true,
  forbidOnly: !!process.env.CI,
  // Playwright's default is half the cores. The tests spend most of their time waiting on the browser and the
  // server, so CI runs one worker per core.
  workers: process.env.CI ? "100%" : undefined,
  reporter: process.env.CI ? [["github"], ["html", { open: "never" }]] : "list",
  use: {
    baseURL,
    // Due dates are calendar days in the browser's timezone; the tests compute them in UTC too.
    timezoneId: "UTC",
    trace: "retain-on-failure",
  },
  projects,
  webServer: {
    // The web app is embedded at compile time, so it's built first. CI's job builds both in steps of their own
    // and runs the binary.
    command: process.env.CI ? JSON.stringify(BINARY) : "npm run build && cd .. && cargo run --locked -q -p server",
    url: `${baseURL}/readyz`,
    timeout: 10 * 60 * 1000,
    reuseExistingServer: false,
    env: {
      DATABASE_URL: "sqlite::memory:",
      BASE_URL: baseURL,
      BIND_ADDR: `127.0.0.1:${port}`,
      LOG_FORMAT: "pretty",
      RUST_LOG: "warn",
    },
  },
});
