// The app shell at each width (ux.md, Layout): the navigation the width calls for, and no page wider
// than the screen.
import type { Locator, Page } from "@playwright/test";

import {
  addHeaps,
  addItem,
  closeItem,
  createTeam,
  expect,
  expectFitsWidth,
  goTo,
  markDoneFromList,
  HEAP_URL,
  itemPane,
  openItem,
  row,
  test,
  type AppPage,
} from "./fixtures";

// Account last: it belongs to no heap, so it has no heap views to go on from.
const pages: AppPage[] = ["Closed", "Activity", "Settings", "Tags", "Parameters", "Open", "Account"];

test("every page fits the screen, with the navigation for its width", async ({ page }) => {
  await addItem(page, "Write up the findings from the customer interviews for the whole team", { effort: "L" });
  const width = page.viewportSize()?.width ?? 0;
  const views = page.getByRole("navigation", { name: "Heap views" });
  await expect(views.getByRole("link", { name: "Open", exact: true })).toBeVisible();

  const box = await views.boundingBox();
  if (width < 640) {
    // The tabs at the bottom, with the heap name at the top to switch heap.
    expect(box && box.y + box.height).toBeCloseTo(page.viewportSize()?.height ?? 0, 0);
    await expect(page.getByRole("button", { name: /^Switch heap/ })).toBeVisible();
  } else if (width < 1024) {
    // The rail.
    expect(box?.width).toBeLessThanOrEqual(80);
    await expect(page.getByRole("button", { name: /^Switch heap/ })).toBeVisible();
  } else {
    // The sidebar, with the heap and its team on the button that switches heap.
    await expect(page.getByRole("button", { name: /^Switch heap: .+ · .+$/ })).toBeVisible();
    // Open says how many items the heap has open.
    await expect(views.getByRole("link", { name: "Open", exact: true })).toContainText("1");
    // The content sits next to the sidebar, not across the screen from it.
    const sidebar = await page.getByRole("complementary", { name: "Heaps and views" }).boundingBox();
    const main = await page.getByRole("main").boundingBox();
    if (!sidebar || !main) throw new Error("the sidebar or the content is not laid out");
    expect(main.x - (sidebar.x + sidebar.width)).toBeLessThanOrEqual(64);
  }

  for (const name of pages) {
    await goTo(page, name);
    await expect(page.getByRole("main")).toBeVisible();
    await expectFitsWidth(page, name);
    if (width >= 1024) {
      // Every page fills the room beside the sidebar, as the list does: its content runs to the block's right-hand
      // padding. The block is at most 92rem wide and centred.
      const blockRight = Math.round(Math.min(width, (width + 92 * 16) / 2));
      await expect
        .poll(
          async () => {
            const main = await page.getByRole("main").boundingBox();
            return blockRight - Math.round((main?.x ?? 0) + (main?.width ?? 0));
          },
          { message: `${name} stops short of the right edge` },
        )
        .toBeLessThanOrEqual(32);
    }
  }
});

test("Activity fits the screen with long entries", async ({ page }) => {
  // A title at the limit with no spaces, renamed to another: the entry holds long before and after values.
  const before = "x".repeat(300);
  const after = "y".repeat(300);
  await addItem(page, before);
  await openItem(page, before);
  await itemPane(page).getByLabel("Title", { exact: true }).fill(after);
  await itemPane(page).getByLabel("Title", { exact: true }).press("Enter");
  await expect(row(page, after)).toBeVisible();
  await closeItem(page);

  await goTo(page, "Activity");
  await expect(page.getByRole("main").getByText(after).first()).toBeVisible();
  await expectFitsWidth(page, "Activity");
});

test("the sidebar's Open count follows adding an item and closing one", async ({ page }) => {
  test.skip((page.viewportSize()?.width ?? 0) < 1024, "Only the sidebar shows the count.");

  const open = page.getByRole("navigation", { name: "Heap views" }).getByRole("link", { name: "Open", exact: true });
  await expect(open).toHaveText(/^Open\s*0$/);
  await addItem(page, "Water the plants");
  await addItem(page, "Feed the cat");
  await expect(open).toHaveText(/^Open\s*2$/);
  await markDoneFromList(page, "Feed the cat");
  await expect(row(page, "Feed the cat")).toHaveCount(0);
  await expect(open).toHaveText(/^Open\s*1$/);
});

/** Opens the heap switcher from whichever button the width shows, and returns its panel. */
async function openSwitcher(page: Page) {
  await page.getByRole("button", { name: /^Switch heap/ }).click();
  const heaps = page.getByRole("dialog", { name: "Heaps" });
  await expect(heaps).toBeVisible();
  return heaps;
}

/** Heaps that, with the one the test starts on, make the list long enough (8) for search and Recent. */
const MORE_HEAPS = ["Alpha", "Bravo", "Charlie", "Delta", "Echo", "Foxtrot", "Golf"];

const isNarrow = (page: Page) => (page.viewportSize()?.width ?? 0) < 640;
const isCoarse = (page: Page) => page.evaluate(() => matchMedia("(pointer: coarse)").matches);

test("the heap switcher opens another heap", async ({ page }) => {
  await addHeaps(page, ["Garden"]);
  const startUrl = page.url();
  const heaps = await openSwitcher(page);
  // The heap on screen is checked.
  await expect(heaps.getByRole("menuitem", { name: /, current$/ })).toHaveCount(1);
  // Rows are links, under the app's base path, so they open in a new tab and can be copied.
  const current = new URL(page.url()).pathname;
  await expect(heaps.getByRole("menuitem", { name: /, current$/ })).toHaveAttribute("href", current);
  const garden = heaps.getByRole("menuitem", { name: "Garden" });
  await expect(garden).toHaveAttribute("href", current.replace(/[^/]+$/, "garden"));
  // A plain click navigates in place, without reloading the page.
  await page.evaluate(() => ((window as unknown as { kept: boolean }).kept = true));
  await garden.click();
  await expect(page).toHaveURL(/\/heaps\/garden$/);
  expect(await page.evaluate(() => (window as unknown as { kept?: boolean }).kept)).toBe(true);
  await expect(page).not.toHaveURL(startUrl);
  await expect(heaps).toHaveCount(0);
});

test("each heap in the switcher shows its open count", async ({ page }) => {
  await addHeaps(page, ["Garden"]);
  await addItem(page, "Water the plants");
  await addItem(page, "Feed the cat");
  const heaps = await openSwitcher(page);
  // Shown on the right, and heard as part of the row's name.
  await expect(heaps.getByRole("menuitem", { name: /, 2 open\s*, current$/ })).toHaveText(/2$/);
  await expect(heaps.getByRole("menuitem", { name: /^Garden\s*, 0 open$/ })).toHaveText(/0$/);
});

test("the open counts follow items added elsewhere every 30 s", async ({ page, heapPath }) => {
  // A faked clock, so 30 s pass at once; installed before the page loads, so the app's timers use it.
  await page.clock.install();
  await page.reload();
  await expect(page.getByRole("button", { name: /^Switch heap/ })).toBeVisible();

  // An item added through the API, as an agent or a teammate would, reaches the count on the next poll, with no
  // reload, focus or write of the person's own.
  const created = await page.request.post(`/api/v1${heapPath}/items`, {
    headers: { "x-csrf-protection": "1" },
    data: { title: "Water the plants", need: "expected" },
  });
  expect(created.ok()).toBe(true);
  await page.clock.fastForward(30_000);
  const heaps = await openSwitcher(page);
  await expect(heaps.getByRole("menuitem", { name: /, 1 open\s*, current$/ })).toBeVisible();
});

test("a modifier-click on a heap opens it in a new tab", async ({ page }) => {
  await addHeaps(page, ["Garden"]);
  const heaps = await openSwitcher(page);
  const modifier = process.platform === "darwin" ? "Meta" : "Control";
  const [tab] = await Promise.all([
    page.context().waitForEvent("page"),
    heaps.getByRole("menuitem", { name: "Garden" }).click({ modifiers: [modifier] }),
  ]);
  await expect(tab).toHaveURL(/\/heaps\/garden$/);
});

test("the heap switcher starts a new heap in the heap's team", async ({ page }) => {
  const heaps = await openSwitcher(page);
  await heaps.getByRole("button", { name: /^New heap in / }).click();
  await heaps.getByLabel(/^Name of the new heap in /).fill("Garden");
  await heaps.getByRole("button", { name: "Add heap" }).click();
  await expect(heaps).toHaveCount(0);
  await expect(page).toHaveURL(/\/heaps\/garden$/);
  await expect(page.getByRole("button", { name: "Switch heap: Garden" })).toBeVisible();
});

test("the key hints stay whole under the New heap button when the team's name is long", async ({ page }) => {
  await createTeam(page, "The Department of Long Names");
  await page.getByRole("button", { name: "+ New heap" }).click();
  await page.getByLabel("New heap name").fill("Launch");
  await page.getByRole("button", { name: "Add heap" }).click();
  await page
    .getByRole("region", { name: "Heaps" })
    .getByRole("link", { name: /Launch/ })
    .click();
  await expect(page).toHaveURL(/\/heaps\/launch$/);
  const heaps = await openSwitcher(page);
  await expect(heaps.getByRole("button", { name: /^New heap in / })).toBeVisible();
  // The hints are for a keyboard: a phone, or a finger on a tablet, has none.
  test.skip(isNarrow(page) || (await isCoarse(page)), "no key hints without a keyboard");

  const hints = heaps.getByText("↑↓ move · ↵ open · esc");
  await expect(hints).toBeVisible();
  await expect
    .poll(async () => {
      const panel = await heaps.boundingBox();
      const box = await hints.boundingBox();
      if (!panel || !box) return false;
      return (
        Math.round(box.x) >= Math.round(panel.x) && Math.round(box.x + box.width) <= Math.round(panel.x + panel.width)
      );
    })
    .toBe(true);
});

test("a heap made from the switcher takes the link name given", async ({ page }) => {
  const heaps = await openSwitcher(page);
  await heaps.getByRole("button", { name: /^New heap in / }).click();
  await heaps.getByLabel(/^Name of the new heap in /).fill("Garden");
  await heaps.getByLabel(/^Link name of the new heap in /).fill("veg");
  await expect(heaps.getByText(/\/heaps\/veg$/)).toBeVisible();
  await heaps.getByRole("button", { name: "Add heap" }).click();
  await expect(page).toHaveURL(/\/heaps\/veg$/);
  await expect(page.getByRole("button", { name: "Switch heap: Garden" })).toBeVisible();

  // The same link name again is taken: the error is under Link name, which gets focus, and typing clears it.
  const again = await openSwitcher(page);
  await again.getByRole("button", { name: /^New heap in / }).click();
  await again.getByLabel(/^Name of the new heap in /).fill("Allotment");
  const link = again.getByLabel(/^Link name of the new heap in /);
  await link.fill("veg");
  await again.getByRole("button", { name: "Add heap" }).click();
  await expect(link).toHaveAttribute("aria-invalid", "true");
  await expect(link).toHaveAccessibleDescription("That's taken. Pick another.");
  await expect(link).toBeFocused();
  await link.press("End");
  await link.pressSequentially("-2");
  await expect(link).not.toHaveAttribute("aria-invalid");
});

test("a short list of heaps has no search and no Recent", async ({ page }) => {
  await addHeaps(page, MORE_HEAPS.slice(0, 5));
  const heaps = await openSwitcher(page);
  await expect(heaps.getByRole("menuitem", { name: "Alpha" })).toBeVisible();
  await expect(heaps.getByLabel("Find a heap")).toHaveCount(0);
  await expect(heaps.getByText("Recent", { exact: true })).toHaveCount(0);
});

test("a long list of heaps is searched as you type, and Enter opens the first match", async ({ page }) => {
  await addHeaps(page, ["Q4 planning", "Meal planning", ...MORE_HEAPS.slice(0, 5)]);
  const heaps = await openSwitcher(page);
  const field = heaps.getByLabel("Find a heap");
  await expect(field).toBeVisible();
  await field.fill("plan");
  await expect(heaps.getByRole("menuitem")).toHaveText([/Meal planning/, /Q4 planning/, /^New heap “plan” in /]);
  await expect(heaps.getByRole("status")).toHaveText("2 heaps");
  await expect(heaps.locator("mark").first()).toHaveText("plan");
  await field.press("Enter");
  await expect(page).toHaveURL(/\/heaps\/meal-planning$/);
  await expect(heaps).toHaveCount(0);
});

test("searching for a heap that isn't there offers to make it, named as typed", async ({ page }) => {
  await addHeaps(page, MORE_HEAPS);
  const heaps = await openSwitcher(page);
  await heaps.getByLabel("Find a heap").fill("Roadmap");
  await expect(heaps.getByText("No heap matches “Roadmap”", { exact: true })).toBeVisible();
  await expect(heaps.getByRole("status")).toHaveText(/^No heap matches “Roadmap”\./);
  await expect(heaps.getByText(/^Searched all 8 heaps/)).toBeVisible();
  await heaps.getByRole("menuitem", { name: /^New heap “Roadmap” in / }).click();
  const name = heaps.getByLabel(/^Name of the new heap in /);
  await expect(name).toHaveValue("Roadmap");
  await expect(name).toBeFocused();
  await heaps.getByRole("button", { name: "Add heap" }).click();
  await expect(page).toHaveURL(/\/heaps\/roadmap$/);
  await expect(heaps).toHaveCount(0);
});

test("the arrow keys move through the heaps from the search field", async ({ page }) => {
  test.skip(isNarrow(page), "A phone has no keyboard.");
  test.skip(await isCoarse(page), "A coarse pointer doesn't focus the search field, so as not to raise a keyboard.");
  await addHeaps(page, MORE_HEAPS);
  const start = page.url();
  const heaps = await openSwitcher(page);
  await expect(heaps.getByLabel("Find a heap")).toBeFocused();
  // The first row is the team's root heap, the one to start on; the heaps under it follow.
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await expect(heaps).toHaveCount(0);
  await expect(page).toHaveURL(HEAP_URL);
  expect(page.url()).not.toBe(start);
});

test("Escape clears the search first and then closes the switcher, with focus back on its button", async ({ page }) => {
  test.skip(isNarrow(page), "A phone has no keyboard.");
  await addHeaps(page, MORE_HEAPS);
  const opener = page.getByRole("button", { name: /^Switch heap/ });
  const heaps = await openSwitcher(page);
  const field = heaps.getByLabel("Find a heap");
  await field.fill("alp");
  await page.keyboard.press("Escape");
  await expect(heaps).toBeVisible();
  await expect(field).toHaveValue("");
  await page.keyboard.press("Escape");
  await expect(heaps).toHaveCount(0);
  await expect(opener).toBeFocused();
});

test("archived heaps are folded away, and found by search", async ({ page }) => {
  await addHeaps(page, ["Old news"]);
  const start = new URL(page.url()).pathname;
  await page.goto(start.replace(/[^/]+$/, "old-news"));
  await expect(page.getByRole("button", { name: /^Switch heap: Old news/ })).toBeVisible();
  await goTo(page, "Settings");
  await page.getByRole("button", { name: "Archive heap" }).click();
  await expect(page.getByRole("status").filter({ hasText: "This heap is archived and read-only." })).toBeVisible();
  await page.goto(start);

  let heaps = await openSwitcher(page);
  await expect(heaps.getByRole("menuitem", { name: "Old news" })).toHaveCount(0);
  await heaps.getByRole("menuitem", { name: "1 archived" }).click();
  // An archived heap shows no open count.
  await expect(heaps.getByRole("menuitem", { name: "Old news (archived)" })).toHaveText(/^Old news \(archived\)$/);
  // The row stays as the toggle, so keyboard focus stays where it was.
  await expect(heaps.getByRole("menuitem", { name: "1 archived" })).toHaveCount(0);
  await expect(heaps.getByRole("menuitem", { name: "Hide archived" })).toBeVisible();

  // Searching finds it, tagged, once the list is long.
  await page.keyboard.press("Escape");
  await addHeaps(page, MORE_HEAPS);
  heaps = await openSwitcher(page);
  await heaps.getByLabel("Find a heap").fill("old");
  const found = heaps.getByRole("menuitem", { name: /Old news/ });
  await expect(found).toContainText("archived");
  await expect(heaps.getByRole("status")).toHaveText("1 heap");
  // Unarchived results keep their count.
  await heaps.getByLabel("Find a heap").fill("alpha");
  await expect(heaps.getByRole("menuitem", { name: /^Alpha · in Personal\s*, 0 open$/ })).toBeVisible();
});

test("Recent lists the heaps opened last, without the one on screen", async ({ page }) => {
  await addHeaps(page, MORE_HEAPS);
  const start = new URL(page.url()).pathname;
  await page.goto(start.replace(/[^/]+$/, "alpha"));
  await expect(page.getByRole("button", { name: /^Switch heap: Alpha/ })).toBeVisible();
  await page.goto(start.replace(/[^/]+$/, "bravo"));
  await expect(page.getByRole("button", { name: /^Switch heap: Bravo/ })).toBeVisible();

  const heaps = await openSwitcher(page);
  const recent = heaps.getByRole("group", { name: "Recent" });
  // A Recent shortcut has no open count.
  await expect(recent.getByRole("menuitem", { name: "Alpha", exact: true })).toBeVisible();
  await expect(recent.getByRole("menuitem", { name: "Bravo" })).toHaveCount(0);
  if (isNarrow(page)) {
    // Chips at least 44 px tall.
    const box = await recent.getByRole("menuitem", { name: "Alpha" }).boundingBox();
    expect(Math.round(box?.height ?? 0)).toBeGreaterThanOrEqual(44);
  }
});

test("a team folds in the switcher, and stays folded", async ({ page }) => {
  await addHeaps(page, MORE_HEAPS);
  await createTeam(page, "Acme");

  let heaps = await openSwitcher(page);
  const personal = heaps.getByRole("menuitem", { name: /^Tester's team/ });
  await expect(heaps.getByRole("menuitem", { name: "Alpha" })).toBeVisible();
  await personal.click();
  await expect(heaps.getByRole("menuitem", { name: "Alpha" })).toHaveCount(0);

  await page.keyboard.press("Escape");
  await expect(heaps).toHaveCount(0);
  heaps = await openSwitcher(page);
  await expect(heaps.getByRole("menuitem", { name: "Alpha" })).toHaveCount(0);
  await heaps.getByRole("menuitem", { name: /^Tester's team/ }).click();
  await expect(heaps.getByRole("menuitem", { name: "Alpha" })).toBeVisible();
});

test("on a phone, More opens above the tabs, and + adds an item from any of the heap's pages", async ({ page }) => {
  test.skip((page.viewportSize()?.width ?? 0) >= 640, "Only a phone has the tabs.");

  const tabs = page.getByRole("navigation", { name: "Heap views" });
  await tabs.getByRole("button", { name: "More" }).click();
  const more = page.getByRole("dialog", { name: "More" });
  await expect(more.getByRole("link", { name: "Activity", exact: true })).toBeVisible();
  const tabsBox = await tabs.boundingBox();
  const sheet = await more.boundingBox();
  if (!tabsBox || !sheet) throw new Error("the tabs or More are not laid out");
  expect(sheet.y + sheet.height).toBeLessThanOrEqual(tabsBox.y);
  await page.keyboard.press("Escape");
  await expect(more).toHaveCount(0);

  await goTo(page, "Closed");
  await addItem(page, "Water the plants", {}, { listed: false });
  await goTo(page, "Open");
  await expect(row(page, "Water the plants")).toBeVisible();
});

test("on a phone, a page outside a heap goes back from the top bar, to the page before or else to the heap", async ({
  page,
  heapPath,
}) => {
  test.skip(!isPhone(page), "Only a phone's top bar has Back; the rail and the sidebar stay on every page.");
  const back = page.getByRole("button", { name: "Back", exact: true });
  // A heap's pages have the tabs to go on from.
  await expect(page.getByRole("navigation", { name: "Heap views" })).toBeVisible();
  await expect(back).toHaveCount(0);

  // Back steps through the pages the tab came by.
  await page.getByRole("navigation", { name: "Heap views" }).getByRole("button", { name: "More" }).click();
  await page
    .getByRole("navigation", { name: "More" })
    .getByRole("link", { name: /^Teams( |$)/ })
    .click();
  await expect(page).toHaveURL(/\/teams$/);
  await page
    .getByRole("link", { name: /^Open / })
    .first()
    .click();
  await expect(page).toHaveURL(/\/teams\/[^/]+$/);
  await back.click();
  await expect(page).toHaveURL(/\/teams$/);
  await back.click();
  await expect(page).toHaveURL(HEAP_URL);
  await expect(back).toHaveCount(0);

  // A tab opened on the page, from a link, has nothing before it, so Back opens the heap opened last.
  const linked = await page.context().newPage();
  await linked.goto("/account");
  await expect(linked.getByRole("heading", { name: "Account", level: 1 })).toBeVisible();
  await linked.getByRole("button", { name: "Back", exact: true }).click();
  await expect(linked).toHaveURL(new RegExp(`${heapPath}$`));

  // Once a tab opened from a link has gone on from its page, Back returns there, also to the same team's page.
  await linked.goto("/teams");
  await linked
    .getByRole("link", { name: /^Open / })
    .first()
    .click();
  await expect(linked).toHaveURL(/\/teams\/[^/]+$/);
  const teamPage = linked.url();
  await linked.goto(teamPage);
  await linked.getByRole("button", { name: /^More for / }).click();
  await linked.getByRole("menuitem", { name: "Activity" }).click();
  await expect(linked).toHaveURL(/\/teams\/[^/]+\/activity$/);
  await linked.getByRole("button", { name: "Back", exact: true }).click();
  await expect(linked).toHaveURL(teamPage);
});

test("Sign out is on the Account page, not in the navigation", async ({ page }) => {
  const signOut = page.getByRole("button", { name: "Sign out", exact: true });
  await expect(page.getByRole("navigation", { name: "Heap views" })).toBeVisible();
  await expect(signOut).toHaveCount(0);
  if ((page.viewportSize()?.width ?? 0) < 640) {
    await page.getByRole("navigation", { name: "Heap views" }).getByRole("button", { name: "More" }).click();
    const more = page.getByRole("navigation", { name: "More" });
    await expect(more.getByRole("link").last()).toHaveText(/^Account/);
    await expect(signOut).toHaveCount(0);
    await page.keyboard.press("Escape");
  }

  await goTo(page, "Account");
  await expect(page.getByRole("heading", { name: "Account", exact: true })).toBeVisible();
  await expect(signOut).toHaveCount(1);
});

test("the theme picked on Account holds over a reload and in other tabs, and System follows the device", async ({
  page,
}) => {
  await page.emulateMedia({ colorScheme: "light" });
  const html = page.locator("html");
  // The canvas token, as the page's background shows it.
  const canvasOf = () => page.evaluate(() => getComputedStyle(document.body).backgroundColor);
  const light = "rgb(250, 250, 249)";
  const dark = "rgb(12, 10, 9)";
  await goTo(page, "Account");
  const theme = page.getByRole("radiogroup", { name: "Theme" });
  await expect(theme.getByRole("radio", { name: "System" })).toBeChecked();
  await expect(html).not.toHaveAttribute("data-theme");
  expect(await canvasOf()).toBe(light);
  const other = await page.context().newPage();
  await other.emulateMedia({ colorScheme: "light" });
  await other.goto(page.url());

  await theme.getByRole("radio", { name: "Dark" }).click();
  await expect(html).toHaveAttribute("data-theme", "dark");
  expect(await canvasOf()).toBe(dark);
  expect(await page.evaluate(() => getComputedStyle(document.documentElement).colorScheme)).toBe("dark");
  // Pressing the picked theme again keeps it: there's always one.
  await theme.getByRole("radio", { name: "Dark" }).click();
  await expect(theme.getByRole("radio", { name: "Dark" })).toBeChecked();
  await expect(other.locator("html")).toHaveAttribute("data-theme", "dark");
  await other.close();

  // Dark before the app runs, so a reload doesn't flash light first.
  await page.route("**/assets/*.js", (route) => route.abort());
  await page.reload();
  await expect(html).toHaveAttribute("data-theme", "dark");
  // On <html> itself too, so the browser's own canvas is dark before the CSS loads.
  await expect(html).toHaveCSS("color-scheme", "dark");
  expect(await page.evaluate(() => document.documentElement.style.colorScheme)).toBe("dark");
  expect(await canvasOf()).toBe(dark);
  await page.unrouteAll();
  await page.reload();
  await expect(theme.getByRole("radio", { name: "Dark" })).toBeChecked();

  // Light holds on a dark device, and System follows the device again.
  await page.emulateMedia({ colorScheme: "dark" });
  await theme.getByRole("radio", { name: "Light" }).click();
  await expect(html).toHaveAttribute("data-theme", "light");
  expect(await canvasOf()).toBe(light);
  await theme.getByRole("radio", { name: "System" }).click();
  await expect(html).not.toHaveAttribute("data-theme");
  await expect(html).not.toHaveAttribute("style", /color-scheme/);
  expect(await canvasOf()).toBe(dark);
  await page.emulateMedia({ colorScheme: "light" });
  expect(await canvasOf()).toBe(light);
});

/** The bar the heap's views are in at this width: the phone's tabs, or the sidebar or rail. */
function viewsBar(page: Page) {
  return isPhone(page)
    ? page.getByRole("navigation", { name: "Heap views" })
    : page.getByRole("complementary", { name: "Heaps and views" });
}

function isPhone(page: Page) {
  return (page.viewportSize()?.width ?? 0) < 640;
}

/** `entry` is the active one, and its fill shows against the bar it's in. */
async function expectToStandOut(entry: Locator, bar: Locator) {
  const backgroundOf = (target: Locator) => target.evaluate((element) => getComputedStyle(element).backgroundColor);
  await expect(entry).toHaveAttribute("data-status", "active");
  expect(await backgroundOf(entry)).not.toBe(await backgroundOf(bar));
}

test("the active navigation entry stands out from its bar in either theme", async ({ page }) => {
  const bar = viewsBar(page);
  for (const colorScheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme });
    await expectToStandOut(bar.getByRole("link", { name: "Open", exact: true }), bar);
  }
});

test("on a phone, More shows as active on the pages it holds", async ({ page }) => {
  test.skip(!isPhone(page), "Only the phone's tabs have More.");
  const bar = viewsBar(page);
  await goTo(page, "Activity");
  const more = bar.getByRole("button", { name: "More" });
  await expect(more).toHaveAttribute("aria-current", "true");
  await expectToStandOut(more, bar);
  await goTo(page, "Closed");
  await expect(more).toHaveAttribute("aria-current", "true");
  await goTo(page, "Open");
  await expect(more).not.toHaveAttribute("data-status");
});

test("the heap's team shows in its title and links from the navigation", async ({ page }) => {
  await createTeam(page, "Acme");
  await page.getByRole("button", { name: "+ New heap" }).click();
  await page.getByLabel("New heap name").fill("Launch");
  await page.getByRole("button", { name: "Add heap" }).click();
  await page
    .getByRole("region", { name: "Heaps" })
    .getByRole("link", { name: /Launch/ })
    .click();
  await expect(page).toHaveURL(/\/heaps\/launch$/);

  // The title names the team; on a phone the heap switcher at the top carries it and the heading is for readers.
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Launch · Acme");
  if (isPhone(page)) {
    await expect(page.getByRole("button", { name: "Switch heap: Launch · Acme" })).toBeVisible();
    await page.getByRole("navigation", { name: "Heap views" }).getByRole("button", { name: "More" }).click();
    await page.getByRole("navigation", { name: "More" }).getByRole("link", { name: "Acme Team" }).click();
  } else {
    // Above Teams in the bottom group, and active only on the team's own page.
    const bar = page.getByRole("complementary", { name: "Heaps and views" });
    const team = bar.getByRole("link", { name: "Acme", exact: true });
    const teams = bar.getByRole("link", { name: "Teams", exact: true });
    const [teamBox, teamsBox] = [await team.boundingBox(), await teams.boundingBox()];
    if (!teamBox || !teamsBox) throw new Error("the team or Teams entry is not laid out");
    expect(teamBox.y).toBeLessThan(teamsBox.y);
    await expect(team).not.toHaveAttribute("aria-current", "page");
    await team.click();
    await expect(team).toHaveAttribute("aria-current", "page");
  }
  await expect(page.getByRole("heading", { name: "Acme", level: 1 })).toBeVisible();
  await expect(page).toHaveURL(/\/teams\/acme(-\d+)?$/);
});

test("the personal team reads as the user's team, and its heap's title is the heap name alone", async ({ page }) => {
  await expect(page.getByRole("heading", { level: 1 })).toHaveText(/^[^·]+$/);
  // The sidebar's button names the team on every heap, being the switcher; the phone's top bar doesn't for this one.
  if (isPhone(page)) await expect(page.getByRole("button", { name: /^Switch heap/ })).toHaveAccessibleName(/^[^·]+$/);

  // Everywhere the app names a team, the personal one is "Tester's team"; the sidebar's entry opens it.
  if (isPhone(page)) {
    await page.goto("/teams");
    await page.getByRole("link", { name: "Open Tester's team" }).click();
  } else {
    await page
      .getByRole("complementary", { name: "Heaps and views" })
      .getByRole("link", { name: "Tester's team", exact: true })
      .click();
  }
  await expect(page.getByRole("heading", { name: "Tester's team", level: 1 })).toBeVisible();
  // Its stored name isn't shown, so there's nothing to rename.
  await page.getByRole("button", { name: "More for Tester's team" }).click();
  await expect(page.getByRole("menuitem", { name: "Rename" })).toHaveCount(0);
  await expect(page.getByRole("menuitem", { name: "Activity" })).toBeVisible();
  await page.keyboard.press("Escape");

  await page.goto("/teams");
  await expect(page.getByRole("link", { name: "Open Tester's team" })).toBeVisible();
});

test("on a phone, the rows' chips and buttons scroll under the top bar and the tabs, never over them", async ({
  page,
  heapPath,
}) => {
  test.skip(!isPhone(page), "Only a phone has the sticky top bar and the tabs.");
  const headers = { "x-csrf-protection": "1" };
  const tag = await page.request.post(`/api/v1${heapPath}/tags`, { headers, data: { name: "infra" } });
  expect(tag.status()).toBe(201);
  const param = await page.request.post(`/api/v1${heapPath}/parameters`, {
    headers,
    data: { name: "Energy", options: ["High"] },
  });
  expect(param.status()).toBe(201);
  const energy = (await param.json()) as { id: string; options: { id: string }[] };
  const tagId = (await tag.json()).id as string;
  const high = energy.options[0]?.id ?? "";
  // Enough rows for the list to scroll past both bars.
  for (let n = 1; n <= 20; n++) {
    const made = await page.request.post(`/api/v1${heapPath}/items`, {
      headers,
      data: {
        title: `Item ${n}`,
        need: "expected",
        tag_ids: [tagId],
        parameter_values: { [energy.id]: high },
      },
    });
    expect(made.status()).toBe(201);
  }
  await page.goto(heapPath);
  await expect(row(page, "Item 20")).toBeVisible();
  const top = page.locator("header").filter({ has: page.getByRole("button", { name: /^Switch heap/ }) });
  await expect(top).toBeVisible();
  const tabs = page.getByRole("navigation", { name: "Heap views" });

  // Steps through the page a few pixels at a time, and wherever a row's button sits under a bar, the bar is what a tap
  // there hits. Counts what was checked, so the test can't pass by checking nothing.
  const result = await page.evaluate(
    ([topBar, tabBar]) => {
      const bars = [topBar, tabBar].filter((bar) => bar !== null);
      const checked = { tag: 0, parameter: 0, start: 0 };
      const over: string[] = [];
      const end = document.documentElement.scrollHeight - window.innerHeight;
      for (let y = 0; y <= end; y += 4) {
        window.scrollTo(0, y);
        for (const button of document.querySelectorAll("li:has([data-row-link]) button")) {
          const box = button.getBoundingClientRect();
          if (box.height === 0) continue;
          const cx = box.left + box.width / 2;
          const cy = box.top + box.height / 2;
          for (const bar of bars) {
            const barBox = bar.getBoundingClientRect();
            if (cy <= barBox.top || cy >= barBox.bottom) continue;
            const label = button.getAttribute("aria-label") ?? "";
            if (label.startsWith("Filter by tag")) checked.tag++;
            else if (label.startsWith("Filter by")) checked.parameter++;
            else if (label.startsWith("Start")) checked.start++;
            const hit = document.elementFromPoint(cx, cy);
            if (!hit || !bar.contains(hit)) over.push(`${label} at ${y}`);
          }
        }
      }
      return { checked, over };
    },
    [await top.elementHandle(), await tabs.elementHandle()] as const,
  );
  expect(result.over).toEqual([]);
  expect(result.checked.tag).toBeGreaterThan(0);
  expect(result.checked.parameter).toBeGreaterThan(0);
  expect(result.checked.start).toBeGreaterThan(0);
});

test("on a wide screen, the list fills the room beside the sidebar and an open item narrows it from the right", async ({
  page,
}) => {
  test.skip((page.viewportSize()?.width ?? 0) < 1024, "only a wide screen has the pane beside the list");
  const title = "Write up the findings from the customer interviews";
  await addItem(page, title);
  const sidebar = page.getByRole("complementary", { name: "Heaps and views" });
  const box = async (locator: Locator) => {
    const b = await locator.boundingBox();
    if (!b) throw new Error("not laid out");
    return { x: Math.round(b.x), right: Math.round(b.x + b.width), width: Math.round(b.width) };
  };

  // At 1600 px the block is at its widest (92rem) and centred; at 1024 px it fills the screen.
  for (const width of [1600, 1024]) {
    await page.setViewportSize({ width, height: 900 });
    const blockRight = Math.round(Math.min(width, (width + 92 * 16) / 2));
    const before = { sidebar: await box(sidebar), row: await box(row(page, title)) };
    // With no item open the list runs from next to the sidebar to the block's right-hand padding.
    expect(before.row.x - before.sidebar.right).toBeLessThanOrEqual(32);
    expect(blockRight - before.row.right).toBeLessThanOrEqual(32);

    await openItem(page, title);
    const pane = await box(itemPane(page));
    const open = { sidebar: await box(sidebar), row: await box(row(page, title)) };
    expect(open.sidebar).toEqual(before.sidebar);
    expect(open.row.x).toBe(before.row.x);
    expect(open.row.right).toBeLessThanOrEqual(pane.x);
    expect(pane.right).toBe(blockRight);
    expect(open.row.width).toBeLessThan(before.row.width);

    await closeItem(page);
    expect({ sidebar: await box(sidebar), row: await box(row(page, title)) }).toEqual(before);
  }
});
