// Adding an item (ux.md, Adding an item): where it landed, Add another remembered, the heap chosen in the
// title, the list's filters as the starting point, None for due, and on a phone the chips and More fields.
import {
  addDialog,
  addItem,
  addParameter,
  changeState,
  closeItem,
  expect,
  expectSize,
  goTo,
  isPhone,
  itemPane,
  openItem,
  pickSize,
  row,
  test,
  type Need,
} from "./fixtures";
import type { Page } from "@playwright/test";

/** Opens the Add dialog from the list's button, or on a phone from the tabs' +. */
async function openAdd(page: Page) {
  await page.getByRole("button", { name: "Add item", exact: true }).click();
  await expect(addDialog(page)).toBeVisible();
}

/** Fills in the title and the need of the item in the Add dialog. */
async function fillIn(page: Page, title: string, need: Need = "Expected") {
  const dialog = addDialog(page);
  await dialog.getByLabel("Title").fill(title);
  await dialog.getByRole("radiogroup", { name: "Need" }).getByRole("radio", { name: need, exact: true }).click();
}

/** Creates the tag `name` and puts it on the item in the Add dialog, on a phone from the sheet + Tag opens. */
async function addNewTag(page: Page, name: string) {
  const phone = isPhone(page);
  if (phone) await addDialog(page).getByRole("button", { name: "+ Tag" }).click();
  const scope = phone ? page.getByRole("dialog", { name: "Tags", exact: true }) : addDialog(page);
  await scope.getByLabel("Add a tag").fill(name);
  // On a wider screen the matches float in a popover outside the dialog.
  await (phone ? scope : page).getByRole("option", { name: `Create heap tag “${name}”` }).click();
  if (phone) await scope.getByRole("button", { name: "Close", exact: true }).click();
  await expect(addDialog(page).getByRole("button", { name: `Remove tag ${name}` })).toBeVisible();
}

/** Chooses the heap `name` from the Add dialog's title. */
async function chooseHeap(page: Page, name: string) {
  await addDialog(page)
    .getByRole("button", { name: /^Heap: / })
    .click();
  const heaps = page.getByRole("dialog", { name: "Add to which heap?" });
  await heaps.getByRole("radio", { name, exact: true }).click();
  await expect(heaps).toHaveCount(0);
}

/** Filters the list to `option` of the Filters panel's `group`. */
async function filterBy(page: Page, group: string, option: string) {
  await page.getByRole("button", { name: "Filters" }).click();
  const filters = page.getByRole("dialog", { name: "Filters" });
  await filters.getByRole("group", { name: group }).getByRole("button", { name: option, exact: true }).click();
  await filters.getByRole("button", { name: "Close" }).click();
  await expect(filters).toHaveCount(0);
}

test("Add says where the item landed, in a toast or in the dialog, and Add another is remembered", async ({ page }) => {
  // Without Add another the dialog closes, and the toast says where the item went, with a way to open it.
  await addItem(page, "Slog", { effort: "XL", impact: "S" });
  const toast = page.getByRole("status").filter({ hasText: "Added “Slog” at #1." });
  await expect(toast).toBeVisible();
  await toast.getByRole("button", { name: "Open it" }).click();
  await expect(itemPane(page).getByLabel("Title", { exact: true })).toHaveValue("Slog");
  await itemPane(page).getByRole("button", { name: "Close", exact: true }).click();
  await expect(itemPane(page)).toHaveCount(0);

  // With it, the dialog says so above the title, with the position from the ranked list.
  await openAdd(page);
  const dialog = addDialog(page);
  await expect(dialog.getByLabel("Add another")).not.toBeChecked();
  await dialog.getByLabel("Add another").check();
  await fillIn(page, "Quick win");
  await pickSize(page, "Effort", "S");
  await pickSize(page, "Impact", "XL");
  await dialog.getByLabel("Title").press("Enter");
  await expect(dialog.getByRole("status")).toContainText(/“Quick win”.* at #1/);
  await fillIn(page, "Middling");
  await pickSize(page, "Effort", "M");
  await pickSize(page, "Impact", "M");
  await dialog.getByLabel("Title").press("Enter");
  await expect(dialog.getByRole("status")).toContainText(/“Middling”.* at #2/);
  await expect(row(page, "Middling")).toBeVisible();

  // Add another stays ticked on this device, also after a reload.
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await page.reload();
  await expect(row(page, "Middling")).toBeVisible();
  await openAdd(page);
  await expect(dialog.getByLabel("Add another")).toBeChecked();
  await fillIn(page, "Last one");
  await dialog.getByLabel("Title").press("Enter");
  await expect(dialog.getByRole("status")).toContainText("“Last one”");

  // Open it, with nothing typed, closes the dialog and opens the item.
  await dialog.getByRole("link", { name: "Open it" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(itemPane(page).getByLabel("Title", { exact: true })).toHaveValue("Last one");
});

test("the next item can be typed and added while the list catches up", async ({ page }) => {
  await openAdd(page);
  const dialog = addDialog(page);
  await dialog.getByLabel("Add another").check();

  // The list takes its time to come back after each add.
  await page.route(/\/api\/v1\/teams\/[^/]+\/heaps\/[^/]+\/items(\?|$)/, async (route) => {
    if (route.request().method() === "GET") await new Promise((done) => setTimeout(done, 1500));
    await route.continue();
  });
  await fillIn(page, "Buy milk");
  await dialog.getByLabel("Title").press("Enter");
  // Cleared as soon as the server has the item, before the list says where it went.
  await expect(dialog.getByLabel("Title")).toHaveValue("");
  await fillIn(page, "Call Sam");
  await expect(dialog.getByRole("status")).toContainText("“Buy milk”");
  await expect(dialog.getByLabel("Title")).toHaveValue("Call Sam");
  await dialog.getByLabel("Title").press("Enter");
  await expect(dialog.getByLabel("Title")).toHaveValue("");
  await expect(dialog.getByRole("status")).toContainText("“Call Sam”");
  await page.unroute(/\/api\/v1\/teams\/[^/]+\/heaps\/[^/]+\/items(\?|$)/);
  await page.keyboard.press("Escape");
  await expect(row(page, "Buy milk")).toBeVisible();
  await expect(row(page, "Call Sam")).toBeVisible();
});

test("an item added before the list has loaded is on the list once it loads", async ({ page, heapPath }) => {
  // Only the phone's tabs offer Add while the list loads; elsewhere it's in the list's header.
  test.skip(!isPhone(page), "Add is in the list's header, which shows once the list has loaded");
  // The list's first fetch is answered only once the add is saved, as on a slow connection: read before the add, its
  // answer comes after it, without the item.
  const items = /\/api\/v1\/teams\/[^/]+\/heaps\/[^/]+\/items(\?|$)/;
  let saved = () => {};
  const isSaved = new Promise<void>((resolve) => (saved = resolve));
  let first = true;
  await page.route(items, async (route) => {
    if (route.request().method() !== "GET" || !first) return route.continue();
    first = false;
    const response = await route.fetch();
    await isSaved;
    // The page may have given up on it by now.
    await route.fulfill({ response }).catch(() => undefined);
  });
  await page.goto(heapPath);
  await page.getByRole("button", { name: "Add item", exact: true }).click();
  const dialog = addDialog(page);
  await dialog.getByLabel("Title").fill("Buy milk");
  await dialog.getByRole("radiogroup", { name: "Need" }).getByRole("radio", { name: "Expected", exact: true }).click();
  const added = page.waitForResponse((r) => items.test(r.url()) && r.request().method() === "POST");
  await dialog.getByLabel("Title").press("Enter");
  expect((await added).status()).toBe(201);
  saved();
  await expect(row(page, "Buy milk")).toBeVisible();
});

test("an add on its way is no draft to discard, and what's changed meanwhile stays", async ({ page }) => {
  const items = /\/api\/v1\/teams\/[^/]+\/heaps\/[^/]+\/items(\?|$)/;
  // The server takes its time to take each item.
  await page.route(items, async (route) => {
    if (route.request().method() === "POST") await new Promise((done) => setTimeout(done, 1500));
    await route.continue();
  });
  await openAdd(page);
  const dialog = addDialog(page);
  await dialog.getByLabel("Add another").check();
  const need = dialog.getByRole("radiogroup", { name: "Need" });

  // Changed while the first add is on its way, the title and the need are the next item's.
  await fillIn(page, "Pay rent");
  await dialog.getByLabel("Title").press("Enter");
  await dialog.getByLabel("Title").fill("Call Sam");
  await need.getByRole("radio", { name: "Critical", exact: true }).click();
  await expect(dialog.getByRole("status")).toContainText("“Pay rent”");
  await expect(dialog.getByLabel("Title")).toHaveValue("Call Sam");
  await expect(need.getByRole("radio", { name: "Critical", exact: true })).toBeChecked();

  // Sent and untouched, there's nothing to discard: Escape closes, and the toast says where it went.
  await dialog.getByLabel("Title").press("Enter");
  await dialog.getByLabel("Title").press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(page.getByRole("status").filter({ hasText: "Added “Call Sam”" })).toBeVisible();
  await page.unroute(items);
  await expect(row(page, "Call Sam")).toBeVisible();
  await expect(row(page, "Pay rent")).toBeVisible();
});

test("an add that lands after its dialog closed leaves the next dialog open", async ({ page }) => {
  const items = /\/api\/v1\/teams\/[^/]+\/heaps\/[^/]+\/items(\?|$)/;
  await page.route(items, async (route) => {
    if (route.request().method() === "POST") await new Promise((done) => setTimeout(done, 1500));
    await route.continue();
  });
  await openAdd(page);
  const dialog = addDialog(page);
  await fillIn(page, "First thing");
  await dialog.getByLabel("Title").press("Enter");
  await dialog.getByLabel("Title").press("Escape");
  await expect(dialog).toHaveCount(0);

  // The first add's answer closes nothing: the next draft stays where it is.
  await openAdd(page);
  await dialog.getByLabel("Title").fill("Second thing");
  await expect(page.getByRole("status").filter({ hasText: "Added “First thing”" })).toBeVisible();
  await expect(dialog.getByLabel("Title")).toHaveValue("Second thing");
  await page.unroute(items);
});

test("an add that fails after the dialog closed says so in a toast", async ({ page }) => {
  const items = /\/api\/v1\/teams\/[^/]+\/heaps\/[^/]+\/items(\?|$)/;
  await page.route(items, async (route) => {
    if (route.request().method() !== "POST") return route.continue();
    await new Promise((done) => setTimeout(done, 1000));
    await route.fulfill({
      status: 500,
      contentType: "application/json",
      body: JSON.stringify({ code: "internal", message: "Something went wrong.", status: 500 }),
    });
  });
  await openAdd(page);
  const dialog = addDialog(page);
  await fillIn(page, "Pay rent");
  await dialog.getByLabel("Title").press("Enter");
  // Sent, so Escape closes without asking; the failure comes after.
  await dialog.getByLabel("Title").press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(page.getByRole("alert").filter({ hasText: "“Pay rent” wasn't added:" })).toBeVisible();
  await expect(row(page, "Pay rent")).toHaveCount(0);
});

test("an item the list's search hides is added without a position", async ({ page }) => {
  await addItem(page, "Water the plants");
  await page.getByLabel("Search items").fill("plants");
  await addItem(page, "Pay the rent", {}, { listed: false });
  const toast = page.getByRole("status").filter({ hasText: "Added “Pay the rent” to " });
  await expect(toast).toBeVisible();
  await expect(toast).not.toContainText("#");
  await page.getByLabel("Search items").fill("");
  await expect(row(page, "Pay the rent")).toBeVisible();
});

test("the item goes into the heap chosen in the dialog's title", async ({ page, heapPath }) => {
  // A second heap to choose, from the team's page.
  await page.goto(heapPath.replace(/\/heaps\/[^/]+$/, ""));
  await page.getByRole("button", { name: "+ New heap" }).click();
  await page.getByLabel("New heap name").fill("Garden");
  await page.getByRole("button", { name: "Add heap" }).click();
  await expect(page.getByRole("region", { name: "Heaps" }).getByText("Garden", { exact: true })).toBeVisible();
  await page.goto(heapPath);
  await expect(page.getByRole("heading", { level: 1 })).toBeAttached();

  // A tag of this heap, which the list is filtered to.
  await openAdd(page);
  const dialog = addDialog(page);
  await fillIn(page, "Sweep the yard");
  await addNewTag(page, "chores");
  await dialog.getByLabel("Title").press("Enter");
  await expect(row(page, "Sweep the yard")).toBeVisible();
  await filterBy(page, "Tags (any)", "chores");

  await openAdd(page);
  await expect(dialog.getByRole("button", { name: "Remove tag chores" })).toBeVisible();
  const label = (await dialog.getByRole("button", { name: /^Heap: / }).getAttribute("aria-label")) ?? "";
  const here = label.replace(/^Heap: /, "");
  await fillIn(page, "Plant the bulbs", "Nice to have");
  await pickSize(page, "Effort", "M");

  // Choosing another heap keeps what's typed and picked, apart from the tags, which belong to a heap.
  await chooseHeap(page, "Garden");
  await expect(page.getByRole("dialog", { name: "Add an item to Garden" })).toBeVisible();
  await expect(dialog.getByLabel("Title")).toHaveValue("Plant the bulbs");
  await expect(
    dialog.getByRole("radiogroup", { name: "Need" }).getByRole("radio", { name: "Nice to have", exact: true }),
  ).toBeChecked();
  await expectSize(page, "Effort", "M");
  await expect(dialog.getByRole("button", { name: "Remove tag chores" })).toHaveCount(0);

  // Back in the heap on screen, the filter's tag is there again.
  await chooseHeap(page, here);
  await expect(page.getByRole("dialog", { name: `Add an item to ${here}` })).toBeVisible();
  await expect(dialog.getByRole("button", { name: "Remove tag chores" })).toBeVisible();
  await expect(dialog.getByLabel("Title")).toHaveValue("Plant the bulbs");
  await chooseHeap(page, "Garden");

  // It isn't in the list on screen, so the toast names the heap instead of a position.
  await dialog.getByLabel("Title").press("Enter");
  await expect(dialog).toHaveCount(0);
  await expect(row(page, "Plant the bulbs")).toHaveCount(0);
  const toast = page.getByRole("status").filter({ hasText: "Added “Plant the bulbs” to Garden." });
  await toast.getByRole("button", { name: "Open it" }).click();
  await expect(page).toHaveURL(/\/heaps\/garden\/items\/[0-9a-z]+$/);
  await expect(itemPane(page).getByLabel("Title", { exact: true })).toHaveValue("Plant the bulbs");
});

test("the dialog starts from the list's filters, also after each item added", async ({ page }) => {
  await openAdd(page);
  await fillIn(page, "Rotate the keys");
  await pickSize(page, "Effort", "S");
  await addNewTag(page, "ops");
  await addDialog(page).getByLabel("Title").press("Enter");
  await expect(row(page, "Rotate the keys")).toBeVisible();
  await addItem(page, "Water the plants", { effort: "L" });

  // Filter the list to the tag and small items.
  await filterBy(page, "Tags (any)", "ops");
  await filterBy(page, "Effort", "S");
  await expect(row(page, "Water the plants")).toHaveCount(0);

  // The new item starts with them, so it shows in the list on screen.
  await openAdd(page);
  const dialog = addDialog(page);
  await expect(dialog.getByRole("button", { name: "Remove tag ops" })).toBeVisible();
  await expectSize(page, "Effort", "S");
  await expectSize(page, "Impact", null);
  await dialog.getByLabel("Add another").check();
  await fillIn(page, "Patch the servers");
  await dialog.getByLabel("Title").press("Enter");
  await expect(dialog.getByRole("status")).toContainText(/“Patch the servers”.* at #[12]/);
  await expect(row(page, "Patch the servers")).toBeVisible();

  // Cleared for the next item, it starts from the filters again.
  await expect(dialog.getByLabel("Title")).toHaveValue("");
  await expect(dialog.getByRole("button", { name: "Remove tag ops" })).toBeVisible();
  await expectSize(page, "Effort", "S");
  await dialog.getByRole("button", { name: "Remove tag ops" }).click();
  await expect(dialog.getByRole("button", { name: "Remove tag ops" })).toHaveCount(0);

  // An item the filters hide is added all the same, and the message says where without a position.
  await dialog.getByLabel("Add another").uncheck();
  await fillIn(page, "Repaint the shed");
  await pickSize(page, "Effort", "L");
  await dialog.getByLabel("Title").press("Enter");
  await expect(dialog).toHaveCount(0);
  await expect(row(page, "Repaint the shed")).toHaveCount(0);
  const toast = page.getByRole("status").filter({ hasText: "Added “Repaint the shed” to " });
  await expect(toast).toBeVisible();
  await expect(toast).not.toContainText("#");
});

test("adding from Find starts from the list's filters and search, as N does", async ({ page }) => {
  await addItem(page, "Water the plants", { effort: "S" });
  await filterBy(page, "Effort", "S");
  await page.getByLabel("Search items").fill("plants");

  await page.locator("body").click({ position: { x: 1, y: 1 } });
  await page.keyboard.press("ControlOrMeta+k");
  const palette = page.getByRole("dialog", { name: "Find", exact: true });
  await palette.getByRole("searchbox", { name: "Find" }).fill("Patch the servers");
  await palette.getByRole("menuitem", { name: /^Add “Patch the servers” as a new item/ }).click();

  // The dialog starts from the list's filters.
  const dialog = addDialog(page);
  await expect(dialog.getByLabel("Title")).toHaveValue("Patch the servers");
  await expectSize(page, "Effort", "S");
  await fillIn(page, "Patch the servers");
  await dialog.getByLabel("Title").press("Enter");
  await expect(dialog).toHaveCount(0);

  // The list's search hides the item, so the message says where without a position.
  const toast = page.getByRole("status").filter({ hasText: "Added “Patch the servers” to " });
  await expect(toast).toBeVisible();
  await expect(toast).not.toContainText("#");
  // Without the search it shows, so it took the filtered effort.
  await page.getByLabel("Search items").fill("");
  await expect(row(page, "Patch the servers")).toBeVisible();
});

test("a parameter the filters pick one option of starts with it, under More fields on a phone", async ({ page }) => {
  await addParameter(page, "Customer", 50, ["Enterprise", "Free"]);
  await goTo(page, "Open");
  await filterBy(page, "Customer (any)", "Enterprise");

  await openAdd(page);
  const dialog = addDialog(page);
  if (isPhone(page)) {
    await expect(dialog.getByRole("button", { name: "More fields" })).toHaveAttribute("aria-expanded", "true");
  }
  await expect(
    dialog.getByRole("radiogroup", { name: "Customer" }).getByRole("radio", { name: "Enterprise", exact: true }),
  ).toBeChecked();
  await fillIn(page, "Renew the contract");
  await dialog.getByLabel("Title").press("Enter");
  await expect(row(page, "Renew the contract")).toContainText("Customer: Enterprise");
  await expect(page.getByRole("status").filter({ hasText: "Added “Renew the contract” at #1." })).toBeVisible();
});

test("a parameter no tag suggests is added through Add parameter; a linked one comes with its tag", async ({
  page,
}) => {
  await addParameter(page, "Energy", 50, ["Low", "High"]);
  await page.getByRole("combobox", { name: "Tags that suggest Energy" }).fill("errand");
  await page.getByRole("option", { name: "Create heap tag “errand”" }).click();
  await expect(page.getByText("No tags suggest Energy yet.")).toHaveCount(0);
  await addParameter(page, "Client", 50, ["Acme", "Globex"]);
  await goTo(page, "Open");

  await openAdd(page);
  const dialog = addDialog(page);
  const phone = isPhone(page);
  await fillIn(page, "Order the parts");
  if (phone) await dialog.getByRole("button", { name: "More fields" }).click();
  const energy = dialog.getByRole("radiogroup", { name: "Energy" });
  const client = dialog.getByRole("radiogroup", { name: "Client" });
  await expect(energy).toHaveCount(0);
  await expect(client).toHaveCount(0);

  // The tag brings its parameter forward; Add parameter offers the one no tag suggests, and only that one.
  if (phone) await dialog.getByRole("button", { name: "+ Tag" }).click();
  const tagScope = phone ? page.getByRole("dialog", { name: "Tags", exact: true }) : dialog;
  await tagScope.getByLabel("Add a tag").fill("errand");
  await (phone ? tagScope : page).getByRole("option", { name: "errand", exact: true }).click();
  if (phone) await tagScope.getByRole("button", { name: "Close", exact: true }).click();
  await expect(energy).toBeVisible();
  await dialog.getByRole("button", { name: "Add parameter" }).click();
  const menu = page.getByRole("menu", { name: "Add parameter" });
  await expect(menu.getByRole("menuitem")).toHaveText(["Client"]);
  await menu.getByRole("menuitem", { name: "Client" }).click();
  // Focus goes into the picker just added.
  await expect(client.getByRole("radio", { name: "Acme", exact: true })).toBeFocused();
  // Nothing is left to add, so the button goes.
  await expect(dialog.getByRole("button", { name: "Add parameter" })).toHaveCount(0);

  // A picked parameter stays with the tag removed; the linked one with no value goes.
  await dialog.getByRole("button", { name: "Remove tag errand" }).click();
  await expect(energy).toHaveCount(0);
  await client.getByRole("radio", { name: "Globex", exact: true }).click();
  // With Add another, the form goes back to how it started: the picked parameter goes, and Add parameter is back.
  await dialog.getByLabel("Add another").check();
  await dialog.getByRole("button", { name: "Add", exact: true }).click();
  await expect(row(page, "Order the parts")).toContainText("Client: Globex");
  await expect(client).toHaveCount(0);
  await expect(dialog.getByRole("button", { name: "Add parameter" })).toBeVisible();
});

test("the message names the group the item went into when something is pinned", async ({ page }) => {
  await addItem(page, "Under way");
  await openItem(page, "Under way");
  await changeState(page, "Start", "main");
  await expect(page.getByRole("heading", { name: "In progress" })).toBeVisible();
  await closeItem(page);

  await addItem(page, "Next thing");
  await expect(page.getByRole("status").filter({ hasText: "Added “Next thing” at #1 in Up next." })).toBeVisible();
});

test("due starts at None in the Add dialog", async ({ page }) => {
  test.skip(isPhone(page), "A phone's due chips have no None: tapping the picked one clears it.");
  await openAdd(page);
  const dialog = addDialog(page);
  const due = dialog.getByRole("radiogroup", { name: "Due" });
  await expect(due.getByRole("radio", { name: "None", exact: true })).toBeChecked();

  await due.getByRole("radio", { name: "next week" }).click();
  await expect(due.getByRole("radio", { name: "None", exact: true })).not.toBeChecked();
  await due.getByRole("radio", { name: "None", exact: true }).click();
  await expect(due.getByRole("radio", { name: "next week" })).not.toBeChecked();
  await expect(due.getByRole("radio", { name: "None", exact: true })).toBeChecked();

  await fillIn(page, "Someday");
  await dialog.getByLabel("Title").press("Enter");
  await expect(row(page, "Someday")).toBeVisible();
  await expect(row(page, "Someday")).not.toContainText("next week");
});

test("the tag suggestions show in full over the dialog's footer, and keep their keys", async ({ page }) => {
  test.skip(isPhone(page), "A phone picks tags in their own sheet, with the suggestions in its flow.");
  await openAdd(page);
  const dialog = addDialog(page);
  await fillIn(page, "Sort the shed");
  // Five tags of the heap that "chore" matches, taken off the item again so they are offered.
  for (const name of ["chore-a", "chore-b", "chore-c", "chore-d", "chore-e"]) await addNewTag(page, name);
  const input = dialog.getByLabel("Add a tag");
  for (let left = 5; left > 0; left--) {
    await input.press("Backspace");
    await expect(dialog.getByRole("button", { name: /^Remove tag / })).toHaveCount(left - 1);
  }

  // Tags is near the dialog's foot: the five matches and Create tag all show, and the footer covers none of them.
  await input.fill("chore");
  const options = page.getByRole("listbox", { name: "Tags" }).getByRole("option");
  await expect(options).toHaveCount(6);
  for (const option of await options.all()) {
    await expect(option).toBeInViewport({ ratio: 1 });
    // Nothing covers it: what's drawn at its middle is the option itself.
    await expect
      .poll(() =>
        option.evaluate((el) => {
          const box = el.getBoundingClientRect();
          return el.contains(document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2));
        }),
      )
      .toBe(true);
  }

  // The keys work as they did: arrows move, Enter picks, Escape clears the text and leaves the dialog open.
  await input.press("ArrowDown");
  await input.press("Enter");
  await expect(dialog.getByRole("button", { name: "Remove tag chore-b" })).toBeVisible();
  await expect(input).toHaveValue("");
  await input.fill("chore");
  await expect(options).toHaveCount(5);
  await input.press("Escape");
  await expect(input).toHaveValue("");
  await expect(options).toHaveCount(0);
  await expect(dialog).toBeVisible();
  await expect(input).toBeFocused();
});

test("on a phone, Add is a sheet of one-tap chips, with More fields", async ({ page }) => {
  test.skip(!isPhone(page), "Only a phone has the chips.");
  await openAdd(page);
  const dialog = addDialog(page);
  await fillIn(page, "Call the plumber");

  // Effort opens a sheet of sizes that closes on a pick; picking the same size again clears it.
  await expectSize(page, "Effort", null);
  await pickSize(page, "Effort", "M");
  await expectSize(page, "Effort", "M");
  await pickSize(page, "Effort", "M");
  await expectSize(page, "Effort", null);
  await pickSize(page, "Impact", "L");

  // The due chips: a tap picks one, a second clears it.
  const due = dialog.getByRole("radiogroup", { name: "Due" });
  await due.getByRole("radio", { name: "next week" }).click();
  await expect(due.getByRole("radio", { name: "next week" })).toBeChecked();
  await due.getByRole("radio", { name: "next week" }).click();
  await expect(due.getByRole("radio", { name: "next week" })).not.toBeChecked();
  await due.getByRole("radio", { name: "next week" }).click();

  // + Tag opens the tag picker in a sheet; the tag's chip takes it off again.
  await addNewTag(page, "home");

  // The context waits under More fields.
  await expect(dialog.getByLabel("Context")).toHaveCount(0);
  await dialog.getByRole("button", { name: "More fields" }).click();
  await dialog.getByLabel("Context").fill("The kitchen tap");

  // Add sits above the keyboard, in the sheet's last row.
  const add = await dialog.getByRole("button", { name: "Add", exact: true }).boundingBox();
  const height = page.viewportSize()?.height ?? 0;
  expect((add?.y ?? 0) + (add?.height ?? 0)).toBeLessThanOrEqual(height);
  expect(Math.round(add?.height ?? 0)).toBeGreaterThanOrEqual(44);
  await dialog.getByRole("button", { name: "Add", exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await expect(row(page, "Call the plumber")).toContainText("next week");
  await expect(row(page, "Call the plumber")).toContainText("home");
});

test("Add can send the note to an agent, and Add another goes back to Don't send", async ({ page }) => {
  test.skip(isPhone(page), "A phone has the Agent chip, in the next test.");
  await openAdd(page);
  const dialog = addDialog(page);
  await dialog.getByLabel("Add another").check();
  await fillIn(page, "Rotate certs");
  const agent = dialog.getByRole("radiogroup", { name: "Agent" });
  await expect(agent.getByRole("radio", { name: "Don't send" })).toBeChecked();
  await expect(dialog.getByRole("button", { name: "Add", exact: true })).toBeVisible();

  // A target brings up the line, and Add becomes Add and send.
  await agent.getByRole("radio", { name: "Defined", exact: true }).click();
  await dialog.getByLabel("A line for the agent (optional)").fill("Use the new CA.");
  await dialog.getByRole("button", { name: "Add and send" }).click();
  await expect(dialog.getByRole("status")).toContainText(
    "Added “Rotate certs” at #1, sent to an agent going to: defined.",
  );

  // The next item starts from Don't send, with no line to show.
  await expect(agent.getByRole("radio", { name: "Don't send" })).toBeChecked();
  await expect(dialog.getByLabel("A line for the agent (optional)")).toHaveCount(0);
  await expect(dialog.getByRole("button", { name: "Add", exact: true })).toBeVisible();

  // A reminder has no Agent row, and a note shows the choice again as it was.
  await agent.getByRole("radio", { name: "All the way" }).click();
  await dialog.getByRole("radio", { name: "Reminder" }).click();
  await expect(dialog.getByRole("radiogroup", { name: "Agent" })).toHaveCount(0);
  await expect(dialog.getByRole("button", { name: "Add and send" })).toHaveCount(0);
  await dialog.getByRole("radio", { name: "Note" }).click();
  await expect(agent.getByRole("radio", { name: "All the way" })).toBeChecked();
});

test("on a phone, the Agent chip opens a sheet and names the target", async ({ page }) => {
  test.skip(!isPhone(page), "Only a phone has the chip.");
  await openAdd(page);
  const dialog = addDialog(page);
  await fillIn(page, "Rotate certs");
  await dialog.getByRole("button", { name: "Agent: Don't send" }).click();
  const sheet = page.getByRole("dialog", { name: "Agent", exact: true });
  await sheet.getByRole("radio", { name: "To with context" }).click();
  await sheet.getByLabel("A line for the agent (optional)").fill("Use the new CA.");
  await sheet.getByRole("button", { name: "Done" }).click();
  await expect(sheet).toHaveCount(0);
  await expect(dialog.getByRole("button", { name: "Agent: To with context" })).toBeVisible();
  await dialog.getByRole("button", { name: "Add and send" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByRole("status").filter({ hasText: "sent to an agent going to: with context" })).toBeVisible();
});
