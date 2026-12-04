// The agent's heaps (ux.md, Agents): My agent's heaps on the Agents page, and "Add <heap> and send" when a send or a
// prepared add is in a heap the agent doesn't take work from. Nothing in the web app runs a loop, so the runs are made
// through the API, as a loop would. Server build only.
import type { Page } from "@playwright/test";

import { addItem, expect, itemPane, row, seed, test } from "./fixtures";

const headers = { "x-csrf-protection": "1" };

/** `team/heap`, as the queue names a heap. */
const refOf = (heapPath: string) =>
  heapPath
    .split("/")
    .filter((part) => part !== "" && part !== "teams" && part !== "heaps")
    .join("/");

/** Takes the test's heap out of the agent's heaps, where the fixture put it. */
async function takeOut(page: Page, heapPath: string) {
  expect((await page.request.delete(`/api/v1${heapPath}/agent`, { headers })).status()).toBe(200);
}

const section = (page: Page) => page.getByRole("region", { name: "My agent's heaps" });

/** Goes to the Agents page through its navigation entry, after a reload so the sets read are the server's. */
async function openAgents(page: Page) {
  await page.reload();
  await page.getByRole("link", { name: "Agents", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Agents", level: 1 })).toBeVisible();
}

async function openSection(page: Page) {
  await openAgents(page);
  await section(page)
    .getByRole("button", { name: /^My agent/ })
    .click();
}

test("the agent's heaps start folded, and a heap added shows with nothing held", async ({ page, heapPath }) => {
  await takeOut(page, heapPath);
  await openAgents(page);
  const toggle = section(page).getByRole("button", { name: "My agent works in no heaps" });
  await expect(toggle).toHaveAttribute("aria-expanded", "false");

  await toggle.click();
  await expect(section(page).getByText("Your agent takes no work yet.")).toBeVisible();
  await section(page).getByRole("button", { name: "Add a heap" }).click();
  await page.getByRole("menuitem").first().click();

  await expect(section(page).getByText("0 held")).toBeVisible();
  await expect(section(page).getByRole("button", { name: "My agent works in 1 heap" })).toBeVisible();
});

test("removing a heap where the agent holds nothing acts at once, and Undo puts it back", async ({ page }) => {
  await openSection(page);
  await expect(section(page).getByText("0 held")).toBeVisible();

  await section(page)
    .getByRole("button", { name: /^Remove/ })
    .click();
  const toast = page.getByRole("status").filter({ hasText: "is out of your agent's heaps." });
  await expect(toast).toBeVisible();
  await expect(section(page).getByText("held")).toHaveCount(0);

  await toast.getByRole("button", { name: "Undo" }).click();
  await expect(section(page).getByText("0 held")).toBeVisible();
});

test("removing a heap where the agent holds items names them, takes them back and says the heap is out", async ({
  page,
  heapPath,
}) => {
  const queued = await seed(page, heapPath, "Rotate the certs", true);
  const running = await seed(page, heapPath, "Update the footer", true);
  const claim = await page.request.post("/api/v1/work/runs", { headers, data: { heaps: [refOf(heapPath)] } });
  expect(claim.status()).toBe(201);
  await openSection(page);
  await expect(section(page).getByText("2 held")).toBeVisible();

  await section(page)
    .getByRole("button", { name: /^Remove/ })
    .click();
  const confirm = section(page).getByRole("alertdialog");
  await expect(confirm).toContainText("Taken back now (1):");
  await expect(confirm).toContainText("Finishes its run first (1):");
  await expect(confirm).toContainText("Rotate the certs");
  await expect(confirm).toContainText("Update the footer");
  await confirm.getByRole("button", { name: "Remove", exact: true }).click();

  await expect(page.getByRole("status").filter({ hasText: "is out of your agent's heaps." })).toBeVisible();
  await expect(section(page).getByText("held")).toHaveCount(0);
  // The queued turn is gone; the running one stays open until its run ends.
  const turns = await Promise.all(
    [queued, running].map(async ({ item }) => (await (await page.request.get(item)).json()).turn),
  );
  expect(turns.filter((turn) => turn === null)).toHaveLength(1);
});

test("a send in a heap the agent doesn't take work from offers to add the heap and send", async ({
  page,
  heapPath,
}) => {
  await takeOut(page, heapPath);
  const { key } = await seed(page, heapPath, "Rotate the certs");
  await page.goto(`${heapPath}/items/${key}`);
  await itemPane(page).getByRole("button", { name: "Send to an agent", exact: true }).click();
  const form = page.getByRole("dialog", { name: "Send to an agent", exact: true });
  await form.getByRole("button", { name: "Send", exact: true }).click();

  await expect(form.getByText(/^Your agent doesn't take work from .+\.$/)).toBeVisible();
  await form.getByRole("button", { name: /^Add .+ and send$/ }).click();

  await expect(itemPane(page).getByRole("button", { name: /^Who has it: / })).toBeVisible();
  const set = await (await page.request.get("/api/v1/me/agent-heaps")).json();
  expect(set.heaps.map((heap: { slug: string }) => heap.slug)).toContain(heapPath.split("/").pop());
});

test("an add in a heap that prepares, outside the set, says it was not sent and offers to add the heap and send", async ({
  page,
  heapPath,
}) => {
  await takeOut(page, heapPath);
  const heap = await (await page.request.get(`/api/v1${heapPath}`)).json();
  const set = await page.request.patch(`/api/v1${heapPath}`, {
    headers: { ...headers, "if-match": String(heap.version) },
    data: { agents_prepare: true },
  });
  expect(set.status()).toBe(200);
  await page.goto(heapPath);

  await addItem(page, "Fresh note", {}, { listed: false });
  const toast = page.getByRole("status").filter({ hasText: "Not sent to an agent" });
  await expect(toast).toBeVisible();
  await toast.getByRole("button", { name: /^Add .+ and send$/ }).click();

  await expect(page.getByRole("status").filter({ hasText: "Sent to an agent" })).toBeVisible();
  await expect(row(page, "Fresh note")).toBeVisible();
});
