// Heaps under heaps (ux.md, Layout, The list, Heap settings): the Heaps group on a heap's list, the parent path above
// its pages, the switcher as a tree and the Parent card.
import type { Page } from "@playwright/test";

import { expect, test } from "./fixtures";

const headers = { "x-csrf-protection": "1" };

/** Makes a heap in the team of `heapPath`, under `parent` if given, and returns its address in the app. */
async function makeHeap(page: Page, heapPath: string, name: string, parent?: { id: string }) {
  const team = /\/teams\/([^/]+)\//.exec(heapPath)?.[1];
  const created = await page.request.post(`/api/v1/teams/${team}/heaps`, {
    headers,
    data: { name, ...(parent && { parent_id: parent.id }) },
  });
  expect(created.status()).toBe(201);
  const heap: { id: string; slug: string } = await created.json();
  return { id: heap.id, path: `/teams/${team}/heaps/${heap.slug}` };
}

/** Opens the heap switcher from whichever button the width shows, and returns its panel. */
async function openSwitcher(page: Page) {
  await page.getByRole("button", { name: /^Switch heap/ }).click();
  const heaps = page.getByRole("dialog", { name: "Heaps" });
  await expect(heaps).toBeVisible();
  return heaps;
}

test("a heap's Open list shows the heaps under it on top, and a row opens that heap", async ({ page, heapPath }) => {
  const kernel = await makeHeap(page, heapPath, "Kernel");
  const scheduler = await makeHeap(page, heapPath, "Scheduler", kernel);
  await makeHeap(page, heapPath, "Drivers", kernel);
  await makeHeap(page, heapPath, "Cache", scheduler);
  const added = await page.request.post(`/api/v1${scheduler.path}/items`, {
    headers,
    data: { title: "Fair queues", need: "expected" },
  });
  expect(added.status()).toBe(201);
  await page.goto(kernel.path);

  const heaps = page.getByRole("region", { name: "Heaps", exact: true });
  await expect(heaps.getByRole("link")).toHaveCount(2);
  await expect(heaps.getByRole("link", { name: "Drivers, heap, 0 open" })).toBeVisible();
  await expect(heaps.getByRole("link", { name: "Scheduler, heap, 1 open" })).toContainText("1 open");

  // They are places to go, not items, so the search doesn't narrow them.
  await page.getByLabel("Search items").fill("no such item");
  await expect(page.getByText("No items match.")).toBeVisible();
  await expect(heaps.getByRole("link")).toHaveCount(2);

  await heaps.getByRole("link", { name: "Scheduler, heap, 1 open" }).click();
  await expect(page).toHaveURL(new RegExp(`${scheduler.path}$`));
  await expect(page.getByRole("link", { name: "Fair queues" })).toBeVisible();
  // A grandchild shows on its parent's page only.
  await expect(page.getByRole("region", { name: "Heaps", exact: true }).getByRole("link")).toHaveText(/Cache/);
});

test("a heap under others shows its parents as links above the page", async ({ page, heapPath }) => {
  const infra = await makeHeap(page, heapPath, "Infra");
  const kernel = await makeHeap(page, heapPath, "Kernel", infra);

  // The team's root heap, here the personal heap, is the top parent of every other heap.
  await page.goto(kernel.path);
  const path = page.getByRole("navigation", { name: "Parent heaps" });
  await expect(path).toHaveText(/^Personal\s*›\s*Infra\s*›$/);
  await page.goto(`${kernel.path}/settings`);
  await expect(path).toHaveText(/^Personal\s*›\s*Infra\s*›$/);

  await path.getByRole("link", { name: "Infra" }).click();
  await expect(page).toHaveURL(new RegExp(`${infra.path}$`));
  await expect(page.getByRole("navigation", { name: "Parent heaps" })).toHaveText(/^Personal\s*›$/);
  await page.getByRole("navigation", { name: "Parent heaps" }).getByRole("link", { name: "Personal" }).click();
  await expect(page).toHaveURL(new RegExp(`${heapPath}$`));
  await expect(page.getByRole("navigation", { name: "Parent heaps" })).toHaveCount(0);
});

test("the switcher shows the heaps as a tree, and search names a child's parent", async ({ page, heapPath }) => {
  const infra = await makeHeap(page, heapPath, "Infra");
  const kernel = await makeHeap(page, heapPath, "Kernel", infra);
  await makeHeap(page, heapPath, "Drivers", kernel);
  await makeHeap(page, heapPath, "Network", infra);
  // Enough heaps for the switcher's search.
  for (const name of ["Filler 1", "Filler 2", "Filler 3", "Filler 4"]) await makeHeap(page, heapPath, name);
  await page.goto(heapPath);

  const heaps = await openSwitcher(page);
  const tree = heaps.getByRole("menuitem", { name: /^(Infra|Kernel|Drivers|Network)\b/ });
  await expect(tree).toHaveText([/^Infra/, /^Kernel/, /^Drivers/, /^Network/]);
  const left = async (name: RegExp) =>
    Math.round((await tree.filter({ hasText: name }).locator(".truncate").boundingBox())?.x ?? 0);
  const [infraX, kernelX, driversX, networkX] = [
    await left(/^Infra/),
    await left(/^Kernel/),
    await left(/^Drivers/),
    await left(/^Network/),
  ];
  expect(kernelX).toBeGreaterThan(infraX);
  expect(driversX).toBeGreaterThan(kernelX);
  expect(networkX).toBe(kernelX);

  await heaps.getByRole("searchbox", { name: "Find a heap" }).fill("Drivers");
  await expect(heaps.getByRole("menuitem", { name: /^Drivers\s*· in Kernel/ })).toBeVisible();
});

test("an admin sets and clears a heap's parent in Settings, with Undo", async ({ page, heapPath }) => {
  const infra = await makeHeap(page, heapPath, "Infra");
  const drivers = await makeHeap(page, heapPath, "Drivers");
  await makeHeap(page, heapPath, "Cache", drivers);
  await page.goto(`${drivers.path}/settings`);

  const trigger = page.getByRole("button", { name: /^Parent: / });
  await expect(trigger).toHaveText(/Personal/);
  await trigger.click();
  const picker = page.getByRole("dialog", { name: "Parent" });
  // Neither the heap itself nor a heap under it can be its parent.
  await expect(picker.getByRole("radio", { name: "Infra" })).toBeVisible();
  await expect(picker.getByRole("radio", { name: "Drivers" })).toHaveCount(0);
  await expect(picker.getByRole("radio", { name: "Cache" })).toHaveCount(0);
  await picker.getByRole("radio", { name: "Infra" }).click();

  const toast = page.getByRole("status").filter({ hasText: "“Drivers” is under Infra now." });
  await expect(toast).toBeVisible();
  const path = page.getByRole("navigation", { name: "Parent heaps" });
  await expect(path).toHaveText(/^Personal\s*›\s*Infra\s*›$/);

  const undone = page.waitForResponse((r) => r.request().method() === "PATCH" && r.url().includes("/heaps/drivers"));
  await toast.getByRole("button", { name: "Undo" }).click();
  await undone;
  await expect(path).toHaveText(/^Personal\s*›$/);
  await expect(trigger).toHaveText(/Personal/);

  // Picked again, the heap shows in its parent's Heaps group.
  await expect(trigger).not.toHaveAttribute("aria-busy");
  await trigger.click();
  await page.getByRole("dialog", { name: "Parent" }).getByRole("radio", { name: "Infra" }).click();
  await expect(page.getByRole("status").filter({ hasText: "“Drivers” is under Infra now." })).toBeVisible();
  await page.goto(infra.path);
  await expect(
    page.getByRole("region", { name: "Heaps", exact: true }).getByRole("link", { name: "Drivers, heap, 0 open" }),
  ).toBeVisible();
});

test("the Parent card is read-only on an archived heap", async ({ page, heapPath }) => {
  const kernel = await makeHeap(page, heapPath, "Kernel");
  const scheduler = await makeHeap(page, heapPath, "Scheduler", kernel);
  const archived = await page.request.post(`/api/v1${scheduler.path}/archive`, { headers });
  expect(archived.status()).toBe(200);

  await page.goto(`${scheduler.path}/settings`);
  const card = page.getByRole("region", { name: "Parent", exact: true });
  await expect(card).toContainText("Under Kernel");
  await expect(card.getByRole("link", { name: "Kernel" })).toHaveAttribute("href", kernel.path);
  await expect(page.getByRole("button", { name: /^Parent: / })).toHaveCount(0);
});

test("a long path folds its middle into a menu that opens the heaps in it", async ({ page, heapPath }) => {
  // Five parents, the root heap among them, fold at every width.
  let parent: { id: string; path: string } | undefined;
  const chain: { id: string; path: string }[] = [];
  for (const name of ["Infra", "Kernel", "Drivers", "Storage", "Nvme"]) {
    parent = await makeHeap(page, heapPath, name, parent);
    chain.push(parent);
  }
  await page.goto((chain.at(-1) as { path: string }).path);

  const path = page.getByRole("navigation", { name: "Parent heaps" });
  await expect(path.getByRole("link")).toHaveText(["Personal", "Storage"]);
  await path.getByRole("button", { name: "More parent heaps" }).click();
  const menu = page.getByRole("menu", { name: "More parent heaps" });
  await expect(menu.getByRole("menuitem")).toHaveText(["Infra", "Kernel", "Drivers"]);
  await menu.getByRole("menuitem", { name: "Kernel" }).click();
  await expect(page).toHaveURL(new RegExp(`${(chain[1] as { path: string }).path}$`));
  await expect(page.getByRole("navigation", { name: "Parent heaps" }).getByRole("link")).toHaveText([
    "Personal",
    "Infra",
  ]);
});

test("archiving a heap with heaps under it asks first, and unarchiving names the heaps that came back", async ({
  page,
  heapPath,
}) => {
  const infra = await makeHeap(page, heapPath, "Infra");
  const kernel = await makeHeap(page, heapPath, "Kernel", infra);
  const drivers = await makeHeap(page, heapPath, "Drivers", kernel);

  await page.goto(`${infra.path}/settings`);
  await page.getByRole("button", { name: "Archive heap" }).click();
  const dialog = page.getByRole("alertdialog", { name: "Archive “Infra” and the heaps under it?" });
  const list = dialog.getByRole("list", { name: "Heaps archived with it" });
  await expect(list.getByRole("listitem")).toHaveText(["Kernel", "Drivers"]);
  const left = async (name: string) => Math.round((await list.getByText(name).boundingBox())?.x ?? 0);
  expect(await left("Drivers")).toBeGreaterThan(await left("Kernel"));
  await expect(dialog.getByText("Unarchiving “Infra” brings them back.")).toBeVisible();

  // Cancel writes nothing.
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Archive heap" })).toBeVisible();

  await page.getByRole("button", { name: "Archive heap" }).click();
  await dialog.getByRole("button", { name: "Archive 3 heaps" }).click();
  const toast = page.getByRole("status").filter({ hasText: "“Infra” and 2 heaps under it are archived." });
  await expect(toast).toBeVisible();
  await expect(page.getByRole("button", { name: "Unarchive heap" })).toBeVisible();

  // Undo brings all three back.
  const undone = page.waitForResponse(
    (r) => r.request().method() === "POST" && r.url().endsWith("/heaps/infra/unarchive"),
  );
  await toast.getByRole("button", { name: "Undo" }).click();
  await undone;
  await expect(page.getByRole("button", { name: "Archive heap" })).toBeVisible();
  await page.goto(`${drivers.path}/settings`);
  await expect(page.getByRole("button", { name: "Archive heap" })).toBeVisible();

  // From the Team page's row menu: the same confirmation.
  const teamPath = infra.path.replace(/\/heaps\/[^/]+$/, "");
  await page.goto(teamPath);
  await page.getByRole("button", { name: "Actions for Infra" }).click();
  await page.getByRole("menuitem", { name: "Archive", exact: true }).click();
  await expect(list.getByRole("listitem")).toHaveText(["Kernel", "Drivers"]);
  await dialog.getByRole("button", { name: "Archive 3 heaps" }).click();
  await expect(
    page.getByRole("status").filter({ hasText: "“Infra” and 2 heaps under it are archived." }),
  ).toBeVisible();

  // A heap under an archived parent points to it, on its Settings and above its pages.
  await page.goto(`${kernel.path}/settings`);
  await expect(page.getByRole("button", { name: "Unarchive heap" })).toBeDisabled();
  await expect(page.getByText("Unarchive Infra first.").first()).toBeVisible();
  await expect(page.getByRole("link", { name: "Infra", exact: true }).last()).toHaveAttribute("href", infra.path);
  await page.goto(kernel.path);
  const notice = page.getByRole("status").filter({ hasText: "This heap is archived and read-only." });
  await expect(notice.getByRole("button", { name: "Unarchive" })).toHaveCount(0);
  await expect(notice).toContainText("Unarchive Infra first.");

  // Unarchiving the parent from the notice above its page names the heaps that came back with it.
  await notice.getByRole("link", { name: "Infra" }).click();
  await expect(page).toHaveURL(new RegExp(`${infra.path}$`));
  await notice.getByRole("button", { name: "Unarchive" }).click();
  await expect(
    page.getByRole("status").filter({ hasText: "“Infra” is unarchived, with Kernel and Drivers." }),
  ).toBeVisible();

  // Kernel, seen archived a moment ago, is not archived now when reached by a link rather than a fresh load.
  await page
    .getByRole("region", { name: "Heaps", exact: true })
    .getByRole("link", { name: /^Kernel, heap/ })
    .click();
  await expect(page).toHaveURL(new RegExp(`${kernel.path}$`));
  await expect(page.getByRole("heading", { name: "Kernel", level: 1 })).toBeVisible();
  await expect(notice).toHaveCount(0);
});
