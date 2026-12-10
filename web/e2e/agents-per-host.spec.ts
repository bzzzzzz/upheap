// Agents on the Agents page (ux.md, Agents): one per host name, made by a claim, each with heaps of its own and Remove
// agent. Nothing in the web app runs a loop, so the claims are made through the API, as a loop would. Server build only.
import type { Page } from "@playwright/test";

import { expect, seed, test } from "./fixtures";

const headers = { "x-csrf-protection": "1" };

/** `team/heap`, as the queue names a heap. */
const refOf = (heapPath: string) =>
  heapPath
    .split("/")
    .filter((part) => part !== "" && part !== "teams" && part !== "heaps")
    .join("/");

/** A claim by the agent named `agent`: the first one makes it. */
async function claim(page: Page, heapPath: string, agent: string) {
  const claimed = await page.request.post("/api/v1/work/runs", { headers, data: { heaps: [refOf(heapPath)], agent } });
  expect(claimed.ok()).toBe(true);
}

/** Goes to the Agents page through its navigation entry, after a reload so what is read is the server's. */
async function openAgents(page: Page) {
  await page.reload();
  await page.getByRole("link", { name: "Agents", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Agents", level: 1 })).toBeVisible();
}

const defaults = (page: Page) => page.getByRole("region", { name: "Default heaps" });
const agentSection = (page: Page, name: string) => page.getByRole("region", { name });

test("with no agent the page has only the Default heaps, with no group heading", async ({ page }) => {
  await openAgents(page);

  await expect(defaults(page)).toBeVisible();
  await expect(page.getByRole("heading", { name: "Where agents take work from" })).toHaveCount(0);
});

test("an agent that claimed is listed, and heaps added to it become its own", async ({ page, heapPath }) => {
  await claim(page, heapPath, "laptop");
  await openAgents(page);

  await expect(page.getByRole("heading", { name: "Where agents take work from", level: 2 })).toBeVisible();
  const laptop = agentSection(page, "laptop");
  await expect(laptop.getByRole("button", { name: "laptop · takes from Default heaps" })).toHaveAttribute(
    "aria-expanded",
    "false",
  );
  await expect(laptop.getByText("claimed today")).toBeVisible();

  await defaults(page)
    .getByRole("button", { name: /^Default heaps/ })
    .click();
  await expect(defaults(page).getByText("Agents without heaps of their own take from these: laptop.")).toBeVisible();

  await laptop.getByRole("button", { name: /^laptop/ }).click();
  await expect(laptop.getByText("No heaps of its own: it takes from Default heaps.")).toBeVisible();
  await laptop.getByRole("button", { name: "Add a heap" }).click();
  await expect(
    page.getByText("laptop will take only from the heaps you add here, not from Default heaps."),
  ).toBeVisible();
  // The warning is the first entry, a line that can't be picked.
  await page.locator('[role="menuitem"]:not([aria-disabled="true"])').first().click();

  await expect(laptop.getByText("0 held")).toBeVisible();
  await expect(laptop.getByRole("button", { name: "laptop · 1 heap of its own" })).toBeVisible();
});

test("taking an agent's only heap out puts it back on the Default heaps, and Undo restores it", async ({
  page,
  heapPath,
}) => {
  await claim(page, heapPath, "laptop");
  const added = await page.request.put(`/api/v1${heapPath}/agent?agent=laptop`, { headers });
  expect(added.status()).toBe(200);
  await openAgents(page);
  const laptop = agentSection(page, "laptop");
  await laptop.getByRole("button", { name: "laptop · 1 heap of its own" }).click();

  await laptop.getByRole("button", { name: /^Remove(?! agent)/ }).click();
  const toast = page.getByRole("status").filter({ hasText: "laptop takes from Default heaps again." });
  await expect(toast).toBeVisible();
  await expect(laptop.getByRole("button", { name: "laptop · takes from Default heaps" })).toBeFocused();

  await toast.getByRole("button", { name: "Undo" }).click();
  await expect(laptop.getByRole("button", { name: "laptop · 1 heap of its own" })).toBeVisible();
});

test("removing an agent that holds items names them after the first try, then removes it", async ({
  page,
  heapPath,
}) => {
  // The test's heap is the agent's own only: the Default heaps don't reach it, so the agent's item is its alone.
  expect((await page.request.delete(`/api/v1${heapPath}/agent`, { headers })).status()).toBe(200);
  expect((await page.request.put(`/api/v1${heapPath}/agent?agent=laptop`, { headers })).status()).toBe(200);
  await seed(page, heapPath, "Rotate the certs", true);
  await claim(page, heapPath, "laptop");
  await openAgents(page);
  const laptop = agentSection(page, "laptop");
  await laptop.getByRole("button", { name: "laptop · 1 heap of its own" }).click();

  await laptop.getByRole("button", { name: "Remove agent", exact: true }).click();
  const confirm = laptop.getByRole("alertdialog");
  await expect(confirm).toContainText("Remove laptop? Its own heaps go with it.");
  await expect(confirm).toContainText("If a loop on laptop claims again, laptop comes back with no heaps of its own.");
  await expect(confirm).not.toContainText("Rotate the certs");

  await confirm.getByRole("button", { name: "Remove agent", exact: true }).click();
  await expect(confirm).toContainText("Finishes its run first (1): Rotate the certs.");

  // Cancelled, a new press asks afresh: what the agent held then may have changed.
  await confirm.getByRole("button", { name: "Cancel" }).click();
  await expect(confirm).toHaveCount(0);
  await laptop.getByRole("button", { name: "Remove agent", exact: true }).click();
  await expect(confirm).toContainText("Remove laptop? Its own heaps go with it.");
  await expect(confirm).not.toContainText("Rotate the certs");
  await confirm.getByRole("button", { name: "Remove agent", exact: true }).click();
  await expect(confirm).toContainText("Finishes its run first (1): Rotate the certs.");

  await confirm.getByRole("button", { name: "Remove agent", exact: true }).click();
  await expect(page.getByRole("status").filter({ hasText: "laptop is removed." })).toBeVisible();
  await expect(laptop).toHaveCount(0);
  await expect(defaults(page).getByRole("button", { name: /^Default heaps/ })).toBeFocused();
});

/** Sends a note to `laptop`, whose own heap is the test's, and ends its run at the usage limit with `limit`. */
async function hitLimit(page: Page, heapPath: string, limit: Record<string, unknown>) {
  expect((await page.request.delete(`/api/v1${heapPath}/agent`, { headers })).status()).toBe(200);
  expect((await page.request.put(`/api/v1${heapPath}/agent?agent=laptop`, { headers })).status()).toBe(200);
  await seed(page, heapPath, "Rotate the certs", true);
  const claimed = await page.request.post("/api/v1/work/runs", {
    headers,
    data: { heaps: [refOf(heapPath)], agent: "laptop" },
  });
  expect(claimed.status()).toBe(201);
  const { run } = await claimed.json();
  const finished = await page.request.post(`/api/v1/work/runs/${run.id}/finish`, {
    headers,
    data: { limited: true, ...limit },
  });
  expect(finished.status()).toBe(200);
}

test("an agent held by the usage limit says until when and on which item, folded", async ({ page, heapPath }) => {
  await hitLimit(page, heapPath, { limit_resets_at: Date.now() + 2 * 60 * 60 * 1000, limit_window: "five_hour" });
  await openAgents(page);
  const laptop = agentSection(page, "laptop");

  await expect(laptop.getByRole("button", { name: "laptop · 1 heap of its own" })).toHaveAttribute(
    "aria-expanded",
    "false",
  );
  await expect(laptop.getByText(/^Held by the 5-hour usage limit until \S+/)).toBeVisible();
  await expect(laptop.getByText("hit the limit", { exact: false })).toHaveCount(0);

  await laptop.getByRole("link", { name: "Rotate the certs" }).click();
  await expect(page).toHaveURL(/\/items\//);
});

test("once the hold is over, the agent notes when it last hit the limit, and the item unfolded", async ({
  page,
  heapPath,
}) => {
  await hitLimit(page, heapPath, { limit_resets_at: Date.now() - 60 * 1000, limit_window: "seven_day" });
  await openAgents(page);
  const laptop = agentSection(page, "laptop");

  await expect(laptop.getByText("claimed today · hit the limit today")).toBeVisible();
  await expect(laptop.getByText(/^Held by/)).toHaveCount(0);

  await laptop.getByRole("button", { name: "laptop · 1 heap of its own" }).click();
  await expect(
    laptop.getByText(/^Last hit the weekly usage limit today at \d\d:\d\d, on Rotate the certs\.$/),
  ).toBeVisible();
});
