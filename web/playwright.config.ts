// End-to-end tests of the golden paths (architecture.md, Testing §5), at each width, against the real
// server binary with the built web app embedded. The server runs on a fresh in-memory SQLite database, and each
// test registers its own account, so tests share nothing and run in parallel.
import { defineConfig } from "@playwright/test";

import { projects } from "./e2e/projects";

const port = 8139;
const baseURL = `http://127.0.0.1:${port}`;

export default defineConfig({
  testDir: "e2e",
  fullyParallel: true,
  forbidOnly: !!process.env.CI,
  reporter: process.env.CI ? [["github"], ["html", { open: "never" }]] : "list",
  use: {
    baseURL,
    // Due dates are calendar days in the browser's timezone; the tests compute them in UTC too.
    timezoneId: "UTC",
    trace: "retain-on-failure",
  },
  projects,
  webServer: {
    // The web app is built first: a release server embeds it, a debug one reads web/dist. CI's job builds both in
    // steps of their own and names the binary in E2E_SERVER_BINARY.
    command: process.env.E2E_SERVER_BINARY ?? "npm run build && cd .. && cargo run --locked -q -p server",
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
