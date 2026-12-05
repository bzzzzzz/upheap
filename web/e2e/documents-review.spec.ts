// A document review (ux.md, Waiting for me and Documents): an agent asks for a review of a document, Waiting for me
// shows a row that opens the document, and the verdict is given on the document's page after commenting on it. The
// agent's side goes through the API, as a loop would. Server build only.
import type { Page } from "@playwright/test";

import { addToAgentHeaps, expect, fillEditor, isPhone, test } from "./fixtures";

test.beforeEach(async ({ page, heapPath }) => {
  await addToAgentHeaps(page, heapPath);
});

const headers = { "x-csrf-protection": "1" };

/** `team/heap`, as the queue names a heap. */
const refOf = (heapPath: string) =>
  heapPath
    .split("/")
    .filter((part) => part !== "" && part !== "teams" && part !== "heaps")
    .join("/");

async function patch(page: Page, url: string, version: number, data: object) {
  const done = await page.request.patch(url, { headers: { ...headers, "if-match": `"${version}"` }, data });
  expect(done.status()).toBe(200);
  return done.json();
}

test("a document review is opened from Waiting for me and answered on the document's page", async ({
  page,
  heapPath,
}) => {
  // A defined task sent to an agent and claimed by a run.
  const created = await page.request.post(`/api/v1${heapPath}/items`, {
    headers,
    data: { title: "Paint the fence", need: "expected", description: "Why and how" },
  });
  expect(created.status()).toBe(201);
  const { key, version } = await created.json();
  const item = `/api/v1${heapPath}/items/${key}`;
  await patch(page, item, version, { kind: "task" });
  const current = await (await page.request.get(item)).json();
  await patch(page, item, current.version, { stage: "defined" });
  expect((await page.request.post(`${item}/turn`, { headers, data: { reach: "one" } })).status()).toBe(201);
  const claimed = await page.request.post("/api/v1/work/runs", { headers, data: { heaps: [refOf(heapPath)] } });
  expect(claimed.status()).toBe(201);
  const { run } = await claimed.json();

  // The document, then the review of it.
  const published = await page.request.post(`${item}/documents`, {
    headers,
    data: { title: "The plan", source: "Block A.\n\nBlock B.\n" },
  });
  expect(published.status()).toBe(201);
  const asked = await page.request.post(`${item}/questions`, {
    headers: { ...headers, "upheap-run": run.id },
    data: {
      kind: "document_review",
      text: "Is the plan right?",
      document: 1,
    },
  });
  expect(asked.status()).toBe(201);

  // Waiting for me: no reply controls, one Open document button.
  await page.goto("/waiting");
  await expect(page.getByRole("heading", { name: "Waiting for me · 1", level: 1 })).toBeVisible();
  const row = page.getByRole("main").getByRole("listitem").first();
  await expect(row).toContainText("Document review, round 1 · Paint the fence");
  await expect(row).toContainText("Is the plan right?");
  await expect(row).toContainText(`${key}.d1 · v1`);
  await expect(row.getByRole("button", { name: /^(Approve|Request changes)/ })).toHaveCount(0);
  await expect(row.getByRole("textbox")).toHaveCount(0);
  const open = row.getByRole("link", { name: "Open document" });
  if (isPhone(page)) {
    expect(Math.round((await open.boundingBox())?.height ?? 0)).toBeGreaterThanOrEqual(44);
  }
  await open.click();
  await expect(page).toHaveURL(new RegExp(`/items/${key}/d1\\?v=1$`));

  // The verdict panel: Request changes waits for a comment or a note.
  const panel = page.getByRole("region", { name: "Review", exact: true });
  await expect(panel).toContainText("Is the plan right?");
  await expect(panel).toContainText("round 1");
  const changes = panel.getByRole("button", { name: "Request changes", exact: true });
  const wide = (page.viewportSize()?.width ?? 0) >= 1280;
  if (!wide) {
    await panel.getByRole("button", { name: "Note", exact: true }).click();
  }
  await expect(changes).toBeDisabled();
  await expect(panel).toContainText("Add a comment or a note first.");
  if (isPhone(page)) {
    expect(Math.round((await changes.boundingBox())?.height ?? 0)).toBeGreaterThanOrEqual(44);
  }

  // A comment on a block lifts it. It also fetches the item again: that fetch is held here until the reply has landed,
  // so its answer, read before the reply, arrives after it, as it can on a slow machine.
  const itemPath = new RegExp(`/api/v1/teams/[^/]+/heaps/[^/]+/items/${key}$`);
  let release = () => {};
  const released = new Promise<void>((resolve) => (release = resolve));
  let held = false;
  let caught = () => {};
  const isHeld = new Promise<void>((resolve) => (caught = resolve));
  await page.route(itemPath, async (route) => {
    if (held || route.request().method() !== "GET") return route.fallback();
    held = true;
    caught();
    const stale = await route.fetch();
    await released;
    await route.fulfill({ response: stale });
  });
  await page.locator("[data-block-key]").first().hover();
  await page.locator('[id^="open-block:"]').first().click();
  await fillEditor(page.getByRole("textbox", { name: "Comment on this block", exact: true }), "Which fence?");
  await page.getByRole("button", { name: "Comment", exact: true }).click();
  await expect(page.locator("li[id^='thread-']").filter({ hasText: "Which fence?" })).toBeVisible();
  await expect(changes).toBeEnabled();

  await panel.getByRole("textbox", { name: "Note" }).fill("See my comment.");
  await changes.click();
  await expect(panel).toHaveCount(0);
  await expect(page.getByRole("status").filter({ hasText: "Changes requested" })).toHaveCount(1);
  // The held answer, with the review still open, doesn't bring the panel back.
  await isHeld;
  const staleIn = page.waitForResponse((response) => itemPath.test(response.url()));
  release();
  await staleIn;
  await expect(panel).toHaveCount(0);
  await page.unroute(itemPath);

  // The row has left Waiting for me.
  await page.goto("/waiting");
  await expect(page.getByRole("main").getByRole("listitem")).toHaveCount(0);
  const reply = await (await page.request.get(item)).json();
  expect(reply.questions[0].reply.picked).toEqual([1]);
  expect(reply.questions[0].reply.comment).toBe("See my comment.");
});

test("the verdict panel links to the changes since the version the person last reviewed", async ({
  page,
  heapPath,
}) => {
  // A defined task claimed by a run, its document reviewed once with Request changes on v1.
  const created = await page.request.post(`/api/v1${heapPath}/items`, {
    headers,
    data: { title: "Paint the fence", need: "expected" },
  });
  const { key, version } = await created.json();
  const item = `/api/v1${heapPath}/items/${key}`;
  await patch(page, item, version, { kind: "task" });
  await patch(page, item, (await (await page.request.get(item)).json()).version, { stage: "defined" });
  expect((await page.request.post(`${item}/turn`, { headers, data: { reach: "one" } })).status()).toBe(201);
  const claimed = await page.request.post("/api/v1/work/runs", { headers, data: { heaps: [refOf(heapPath)] } });
  const { run } = await claimed.json();
  const ask = async () => {
    const asked = await page.request.post(`${item}/questions`, {
      headers: { ...headers, "upheap-run": run.id },
      data: { kind: "document_review", text: "Is the plan right?", document: 1 },
    });
    expect(asked.status()).toBe(201);
  };
  const documents = `${item}/documents`;
  const published = await page.request.post(documents, {
    headers,
    data: { title: "The plan", source: "Paint it red.\n\nBlock B.\n" },
  });
  expect(published.status()).toBe(201);
  await ask();
  const [first] = (await (await page.request.get(item)).json()).questions;
  await patch(page, `${item}/questions/${first.number}`, first.version, {
    reply: { picked: [1], comment: "Blue, please." },
  });

  // v2, and a second round on it.
  const revised = await page.request.post(`${documents}/1/versions`, {
    headers,
    data: { title: "The plan", source: "Paint it blue.\n\nBlock B.\n" },
  });
  expect(revised.status()).toBe(201);
  await ask();

  await page.goto(`${heapPath}/items/${key}/d1`);
  const panel = page.getByRole("region", { name: "Review", exact: true });
  await expect(panel).toContainText("round 2");
  const since = panel.getByRole("link", { name: "Changes since v1, the version you last reviewed" });
  await since.click();
  await expect(page).toHaveURL(/\?v=2&from=1$/);
  await expect(page.locator("[data-diff-row]").filter({ hasText: "Paint it" }).locator("ins")).toContainText("blue");
  // The comparison it offers is on screen, so the link has gone; the panel stays.
  await expect(panel.getByRole("button", { name: "Approve", exact: true })).toBeVisible();
  await expect(since).toHaveCount(0);
});
