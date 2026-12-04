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

// Select mode (ux.md, The list §19) over the items of the heaps under this one: each bulk action changes an item in its
// own heap.

const checkbox = (page: Page, title: string) => page.getByRole("checkbox", { name: new RegExp(`^${title}`) });

/** Goes into select mode on the list at `path`, with the heaps under it, and selects the rows titled `titles`. */
async function selectWithChildren(page: Page, path: string, titles: string[]) {
  await page.goto(`${path}?children=direct`);
  await expect(row(page, "Fair queues")).toBeVisible();
  await page.getByRole("button", { name: "Select", exact: true }).click();
  for (const title of titles) await checkbox(page, title).click();
  await expect(page.getByRole("status").filter({ hasText: `${titles.length} selected` })).toBeVisible();
}

test("a child's row is selected and marked done in its own heap with this heap's", async ({ page, heapPath }) => {
  const { kernel, scheduler, key } = await seedHeaps(page, heapPath);
  await selectWithChildren(page, kernel.path, ["Own task", "Fair queues"]);
  // In select mode the child's row has no Done button, as this heap's own rows don't.
  await expect(page.getByRole("button", { name: "Mark Fair queues done" })).toHaveCount(0);
  // Its heap's name is plain text, so a tap on it selects the row rather than leaving the page.
  await expect(row(page, "Fair queues").getByRole("link", { name: /^Open heap/ })).toHaveCount(0);

  const childDone = page.waitForResponse(
    (response) => response.request().method() === "PATCH" && response.url().includes(`${scheduler.path}/items/${key}`),
  );
  await page.getByRole("button", { name: "Done", exact: true }).click();
  await page
    .getByRole("alertdialog", { name: "Mark 2 items done?" })
    .getByRole("button", { name: "Mark 2 done" })
    .click();
  expect((await childDone).status()).toBe(200);
  await expect(page.getByRole("status").filter({ hasText: "Marked 2 items done." })).toBeVisible();
  await expect(row(page, "Fair queues")).toHaveCount(0);
  await expect(row(page, "Own task")).toHaveCount(0);

  // The child's own list doesn't have it either.
  await page.goto(scheduler.path);
  await expect(page.getByText("Nothing here yet.")).toBeVisible();
});

test("a selection across this heap and a child moves to another heap at once", async ({ page, heapPath }) => {
  const { kernel } = await seedHeaps(page, heapPath);
  const elsewhere = await makeHeap(page, heapPath, "Elsewhere");
  await selectWithChildren(page, kernel.path, ["Own task", "Fair queues"]);

  await page.getByRole("button", { name: "Move to…" }).click();
  const picker = page.getByRole("dialog", { name: "Move to", exact: true });
  await picker.getByRole("menuitem", { name: "Elsewhere" }).click();
  await picker.getByRole("button", { name: "Move 2", exact: true }).click();
  await expect(page.getByRole("status").filter({ hasText: "Moved 2 items to Elsewhere." })).toBeVisible();
  await expect(row(page, "Fair queues")).toHaveCount(0);

  await page.goto(elsewhere.path);
  await expect(row(page, "Own task")).toBeVisible();
  await expect(row(page, "Fair queues")).toBeVisible();
});

test("a selection of only a child's rows leaves this heap's list once moved", async ({ page, heapPath }) => {
  const { kernel } = await seedHeaps(page, heapPath);
  await makeHeap(page, heapPath, "Elsewhere");
  await selectWithChildren(page, kernel.path, ["Fair queues"]);

  await page.getByRole("button", { name: "Move to…" }).click();
  const picker = page.getByRole("dialog", { name: "Move to", exact: true });
  await picker.getByRole("menuitem", { name: "Elsewhere" }).click();
  await picker.getByRole("button", { name: "Move 1", exact: true }).click();
  await expect(page.getByRole("status").filter({ hasText: "Moved 1 item to Elsewhere." })).toBeVisible();
  await expect(row(page, "Fair queues")).toHaveCount(0);
  await expect(row(page, "Own task")).toBeVisible();
});

test("a child's rows move up into this heap, and this heap's own stay", async ({ page, heapPath }) => {
  const { kernel, scheduler } = await seedHeaps(page, heapPath);
  await selectWithChildren(page, kernel.path, ["Own task", "Fair queues"]);

  await page.getByRole("button", { name: "Move to…" }).click();
  const picker = page.getByRole("dialog", { name: "Move to", exact: true });
  await expect(picker.getByRole("menuitem", { name: "Scheduler" })).toBeEnabled();
  await picker.getByRole("menuitem", { name: "Kernel" }).click();
  await picker.getByRole("button", { name: "Move 1", exact: true }).click();
  await expect(page.getByRole("status").filter({ hasText: "Moved 1 item to Kernel." })).toBeVisible();

  await page.goto(scheduler.path);
  await expect(page.getByText("Nothing here yet.")).toBeVisible();
  await page.goto(kernel.path);
  await expect(row(page, "Own task")).toBeVisible();
  await expect(row(page, "Fair queues")).toBeVisible();
});

test("a heap that holds every selected item is offered as here", async ({ page, heapPath }) => {
  const { kernel } = await seedHeaps(page, heapPath);
  await selectWithChildren(page, kernel.path, ["Fair queues"]);

  await page.getByRole("button", { name: "Move to…" }).click();
  const picker = page.getByRole("dialog", { name: "Move to", exact: true });
  await expect(picker.getByRole("menuitem", { name: "Scheduler (here)" })).toBeDisabled();
  await expect(picker.getByRole("menuitem", { name: "Kernel" })).toBeEnabled();
});

test("a child's item the server refuses is listed and stays selected", async ({ page, heapPath }) => {
  const { kernel, scheduler, key } = await seedHeaps(page, heapPath);
  await selectWithChildren(page, kernel.path, ["Own task", "Fair queues"]);

  // Another edit makes the page's copy of the child's item stale.
  const current = await page.request.get(`/api/v1${scheduler.path}/items/${key}`);
  const { version } = (await current.json()) as { version: number };
  const edited = await page.request.patch(`/api/v1${scheduler.path}/items/${key}`, {
    headers: { ...headers, "if-match": `"${version}"` },
    data: { effort: "l" },
  });
  expect(edited.status()).toBe(200);

  await page.getByRole("button", { name: "Won't do", exact: true }).click();
  await page
    .getByRole("alertdialog", { name: "Close 2 items as won't do?" })
    .getByRole("button", { name: "Close 2", exact: true })
    .click();
  const panel = page.getByRole("dialog", { name: "Not changed", exact: true });
  await expect(panel.getByRole("heading", { name: "Closed 1 of 2 items as won't do." })).toBeVisible();
  await expect(panel).toContainText("Fair queues — ");
  await panel.getByRole("button", { name: "Close" }).filter({ hasText: "Close" }).click();
  await expect(page.getByRole("status").filter({ hasText: "1 selected" })).toBeVisible();
  await expect(checkbox(page, "Fair queues")).toBeChecked();
});

test("a child's heap name opens that heap by click or keyboard, and the rest of its row opens the item", async ({
  page,
  heapPath,
}) => {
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

  // The name is the tab stop after the row's link, and opens the heap's own list, in its own view, not this one's.
  await row(page, "Fair queues").getByRole("link", { name: "Fair queues" }).focus();
  await page.keyboard.press("Tab");
  await expect(name).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("heading", { name: "Scheduler", level: 1 })).toBeVisible();
  await expect(page).toHaveURL((url) => url.pathname === scheduler.path && url.search === "");
  await expect(row(page, "Fair queues")).toBeVisible();

  // And by a click or tap.
  await page.goBack();
  await name.click();
  await expect(page.getByRole("heading", { name: "Scheduler", level: 1 })).toBeVisible();
});
