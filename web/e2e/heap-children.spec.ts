// "Heaps under it" in a heap's Filters panel (ux.md, The list): the list also holds the items of the heaps directly
// under it, each named by its heap, at each width.
import type { Page } from "@playwright/test";

import { closeItem, expect, isPhone, itemPane, markDoneFromList, row, test } from "./fixtures";

const headers = { "x-csrf-protection": "1" };

/** Makes a heap in the team of `heapPath`, under `parent` if given, and returns its ID and address in the app. */
async function makeHeap(page: Page, heapPath: string, name: string, parent?: { id: string }) {
  const team = /\/teams\/([^/]+)\//.exec(heapPath)?.[1];
  const created = await page.request.post(`/api/v1/teams/${team}/heaps`, {
    headers,
    data: { name, ...(parent && { parent_id: parent.id }) },
  });
  expect(created.status()).toBe(201);
  const heap: { id: string; slug: string } = await created.json();
  return { id: heap.id, slug: heap.slug, path: `/teams/${team}/heaps/${heap.slug}` };
}

/** Adds an item to the heap at `path` through the API and returns its key. */
async function addTo(page: Page, path: string, title: string) {
  const created = await page.request.post(`/api/v1${path}/items`, { headers, data: { title, need: "expected" } });
  expect(created.status()).toBe(201);
  return ((await created.json()) as { key: string }).key;
}

/** A heap "Kernel" with the item "Own task", and under it "Scheduler" with the item "Fair queues". */
async function seedHeaps(page: Page, heapPath: string) {
  const kernel = await makeHeap(page, heapPath, "Kernel");
  const scheduler = await makeHeap(page, heapPath, "Scheduler", kernel);
  await addTo(page, kernel.path, "Own task");
  const key = await addTo(page, scheduler.path, "Fair queues");
  return { kernel, scheduler, key };
}

/** Opens the Filters panel: Filters on a tablet or wide screen, Filters & sort on a phone. */
async function openFilters(page: Page) {
  await page.getByRole("button", { name: /^Filters/ }).click();
  const panel = page.getByRole("dialog", { name: isPhone(page) ? "Filters & sort" : "Filters" });
  await expect(panel).toBeVisible();
  return panel;
}

const heapsUnder = (panel: ReturnType<Page["getByRole"]>) => panel.getByRole("radiogroup", { name: "Heaps under it" });

test("a heap with heaps under it can list their items, each named by its heap", async ({ page, heapPath }) => {
  const { kernel, scheduler } = await seedHeaps(page, heapPath);

  // A heap with nothing under it has no such row.
  await page.goto(scheduler.path);
  let panel = await openFilters(page);
  await expect(panel.getByRole("radiogroup", { name: "Reminders to come" })).toBeVisible();
  await expect(heapsUnder(panel)).toHaveCount(0);
  await page.keyboard.press("Escape");

  await page.goto(kernel.path);
  await expect(row(page, "Own task")).toBeVisible();
  await expect(row(page, "Fair queues")).toHaveCount(0);

  panel = await openFilters(page);
  await heapsUnder(panel).getByText("Direct children", { exact: true }).click();
  await expect(row(page, "Fair queues")).toContainText("Scheduler");
  await expect(row(page, "Own task")).not.toContainText("Kernel");
  await expect(page).toHaveURL(/[?&]children=direct/);

  // The chip, and the count on the Filters button.
  const on = page.getByRole("group", { name: "Filters on" });
  await expect(on.getByRole("button", { name: "Remove view setting Heaps under it direct children" })).toBeVisible();
  await expect(page.getByRole("button", { name: /^Filters.*, 1 on$/ })).toBeVisible();

  await panel.getByRole("button", { name: "Reset all" }).click();
  await expect(row(page, "Fair queues")).toHaveCount(0);
  await expect(heapsUnder(panel).getByRole("radio", { name: "Off" })).toBeChecked();
  await expect(page).not.toHaveURL(/children/);
});

test("the chip takes the setting off", async ({ page, heapPath }) => {
  const { kernel } = await seedHeaps(page, heapPath);
  await page.goto(`${kernel.path}?children=direct`);
  await expect(row(page, "Fair queues")).toBeVisible();
  await page
    .getByRole("group", { name: "Filters on" })
    .getByRole("button", { name: "Remove view setting Heaps under it direct children" })
    .click();
  await expect(row(page, "Fair queues")).toHaveCount(0);
  await expect(row(page, "Own task")).toBeVisible();
});

test("rows can't be placed by hand while the heaps under it are listed", async ({ page, heapPath, isMobile }) => {
  test.skip(isMobile, "A wide screen drags by the grip.");
  const { kernel } = await seedHeaps(page, heapPath);
  await addTo(page, kernel.path, "Second own task");

  await page.goto(kernel.path);
  await expect(row(page, "Own task").locator("[data-row-grip]")).toHaveCount(1);

  await page.goto(`${kernel.path}?children=direct`);
  await expect(row(page, "Fair queues")).toBeVisible();
  await expect(page.locator("[data-row-grip]")).toHaveCount(0);
});

test("a child's item opens over the list and is changed in its own heap", async ({ page, heapPath }) => {
  const { kernel, scheduler, key } = await seedHeaps(page, heapPath);

  await page.goto(`${kernel.path}?children=direct`);
  await row(page, "Fair queues").getByRole("link", { name: "Fair queues" }).click();
  await expect(itemPane(page).getByLabel("Title", { exact: true })).toHaveValue("Fair queues");
  await expect(page).toHaveURL(new RegExp(`${kernel.path}/items/${key}\\?.*in=${scheduler.slug}`));
  await expect(page.getByRole("link", { name: /^Fair queues/ })).toHaveAttribute("aria-current", /./);
  await expect(page.getByRole("link", { name: /^Own task/ })).not.toHaveAttribute("aria-current", /./);

  // From a child's item, the parent's own row opens in the parent, and `in` doesn't stay. On a phone the item covers
  // the list, so there is no row to click.
  if (!isPhone(page)) {
    await row(page, "Own task").getByRole("link", { name: "Own task" }).click();
    await expect(itemPane(page).getByLabel("Title", { exact: true })).toHaveValue("Own task");
    await expect(page).not.toHaveURL(/in=/);
    await row(page, "Fair queues").getByRole("link", { name: "Fair queues" }).click();
    await expect(itemPane(page).getByLabel("Title", { exact: true })).toHaveValue("Fair queues");
  }

  // Closing returns to the parent's list, still with the children.
  await closeItem(page);
  await expect(page).toHaveURL(new RegExp(`${kernel.path}\\?.*children=direct`));
  await expect(page).not.toHaveURL(/in=/);

  const done = page.waitForResponse(
    (response) => response.request().method() === "PATCH" && response.url().includes(`${scheduler.path}/items/${key}`),
  );
  await markDoneFromList(page, "Fair queues");
  expect((await done).status()).toBe(200);
  await expect(row(page, "Fair queues")).toHaveCount(0);
  await expect(row(page, "Own task")).toBeVisible();
});

test("a view saved with the heaps under it turns them on again", async ({ page, heapPath }) => {
  const { kernel } = await seedHeaps(page, heapPath);
  await page.goto(`${kernel.path}?children=direct`);
  await expect(row(page, "Fair queues")).toBeVisible();

  let panel = await openFilters(page);
  await panel.getByRole("button", { name: "Save as view…" }).click();
  await panel.getByLabel("View name").fill("With children");
  await panel.getByLabel("View name").press("Enter");
  await expect(panel.getByRole("button", { name: "With children, current view", exact: true })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog")).toHaveCount(0);

  await page.goto(kernel.path);
  await expect(row(page, "Fair queues")).toHaveCount(0);
  panel = await openFilters(page);
  await panel.getByRole("button", { name: "With children", exact: true }).click();
  await expect(row(page, "Fair queues")).toBeVisible();
  await expect(
    page
      .getByRole("group", { name: "Filters on" })
      .getByRole("button", { name: "Remove view setting Heaps under it direct children" }),
  ).toBeVisible();
});

test("a child's heap name opens that heap, and the rest of its row opens the item", async ({ page, heapPath }) => {
  const { kernel, scheduler, key } = await seedHeaps(page, heapPath);

  await page.goto(`${kernel.path}?children=direct`);
  const name = row(page, "Fair queues").getByRole("link", { name: "Open heap Scheduler" });
  await expect(name).toBeVisible();
  await expect(row(page, "Own task").getByRole("link", { name: /^Open heap/ })).toHaveCount(0);

  // A click on the row away from its name and its buttons opens the item.
  const box = await row(page, "Fair queues").boundingBox();
  await row(page, "Fair queues").click({ position: { x: Math.round(box?.width ?? 0) - 70, y: 12 } });
  await expect(itemPane(page).getByLabel("Title", { exact: true })).toHaveValue("Fair queues");
  await expect(page).toHaveURL(new RegExp(`${kernel.path}/items/${key}\\?.*in=${scheduler.slug}`));
  await closeItem(page);

  // The name opens the heap's own list, in its own view, not this one's.
  await name.click();
  await expect(page.getByRole("heading", { name: "Scheduler", level: 1 })).toBeVisible();
  await expect(page).toHaveURL((url) => url.pathname === scheduler.path && url.search === "");
  await expect(row(page, "Fair queues")).toBeVisible();
});

test("a child's heap name is the tab stop after its row's link", async ({ page, heapPath }) => {
  const { kernel, scheduler } = await seedHeaps(page, heapPath);

  await page.goto(`${kernel.path}?children=direct`);
  await row(page, "Fair queues").getByRole("link", { name: "Fair queues" }).focus();
  await page.keyboard.press("Tab");
  await expect(row(page, "Fair queues").getByRole("link", { name: "Open heap Scheduler" })).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("heading", { name: "Scheduler", level: 1 })).toBeVisible();
  await expect(page).toHaveURL((url) => url.pathname === scheduler.path);
});
