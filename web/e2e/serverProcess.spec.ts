// The fixtures' own servers (serverProcess.ts) when another process holds the port picked for them: the fixture
// must end up talking to its own server, never to the one already there.
import { createServer } from "node:http";

import { expect, test } from "@playwright/test";

import { findFreePort, startServer, stopServer } from "./serverProcess";

test("a fixture's server whose port another server took starts on another port, and the other server gets nothing", async () => {
  // It starts no browser, so one width is enough.
  test.skip(test.info().project.name !== "desktop");
  const requests: string[] = [];
  const other = createServer((request, response) => {
    requests.push(request.url ?? "");
    response.end("ready");
  });
  const takenPort = await findFreePort();
  await new Promise<void>((resolve) => other.listen(takenPort, "127.0.0.1", resolve));
  const ports = [takenPort];
  try {
    const server = await startServer(
      (baseURL) => {
        const url = new URL(baseURL);
        return {
          ...process.env,
          DATABASE_URL: "sqlite::memory:",
          BASE_URL: baseURL,
          BIND_ADDR: `${url.hostname}:${url.port}`,
        };
      },
      async () => ports.shift() ?? findFreePort(),
    );
    try {
      expect(server.baseURL).not.toBe(`http://127.0.0.1:${takenPort}`);
      expect((await fetch(`${server.baseURL}/readyz`)).ok).toBe(true);
    } finally {
      await stopServer(server);
    }
    expect(requests).toEqual([]);
  } finally {
    await new Promise((resolve) => other.close(resolve));
  }
});
