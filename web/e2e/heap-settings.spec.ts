// The heap's settings (ux.md, Heap settings): General, Context, Tags, Parameters and Ranking as tabs, each at its own path.
import { addHeaps, addItem, expect, expectOrder, fillEditor, goTo, openChildHeap, test } from "./fixtures";

test("General renames the heap, changes its link name and archives it", async ({ page }) => {
  const heapPath = await openChildHeap(page);
  await goTo(page, "Settings");
  await expect(page).toHaveURL(new RegExp(`${heapPath}/settings$`));
  const tabs = page.getByRole("navigation", { name: "Settings" });
  await expect(tabs.getByRole("link", { name: "General" })).toHaveAttribute("aria-current", "page");

  await page.getByLabel("Heap name").fill("Allotment");
  await page.getByRole("button", { name: "Save" }).click();
  await expect(page.getByRole("button", { name: /^Switch heap: Allotment/ }).first()).toBeAttached();

  // A new link name moves the page to the heap's new path, with the heap
  // shown at once and focus still in the field. To a finger, focus isn't moved back to the field, which would bring
  // the on-screen keyboard back up.
  const linkName = page.getByLabel("Heap link name");
  await linkName.fill("allotment");
  await expect(page.getByText(`New link: ${heapPath.replace(/[^/]+$/, "allotment")}.`)).toBeVisible();
  await page.getByRole("button", { name: "Save" }).click();
  await expect(page).toHaveURL(/\/heaps\/allotment\/settings$/);
  if (await page.evaluate(() => window.matchMedia("(pointer: coarse)").matches)) {
    await expect(linkName).not.toBeFocused();
  } else {
    await expect(linkName).toBeFocused();
  }
  await expect(linkName).toHaveValue("allotment");
  await expect(page.getByText("Loading…")).toHaveCount(0);

  // Archiving offers Undo in the toast; Unarchive is the other way back.
  await page.getByRole("button", { name: "Archive heap" }).click();
  await expect(page.getByRole("status").filter({ hasText: "This heap is archived and read-only." })).toBeVisible();
  const toast = page.getByRole("status").filter({ hasText: "is archived." }).filter({ hasText: "Undo" });
  await toast.getByRole("button", { name: "Undo" }).click();
  await expect(page.getByRole("button", { name: "Archive heap" })).toBeVisible();
  await expect(page.getByRole("status").filter({ hasText: "This heap is archived and read-only." })).toHaveCount(0);
  await page.getByRole("button", { name: "Archive heap" }).click();
  await expect(page.getByRole("status").filter({ hasText: "This heap is archived and read-only." })).toBeVisible();
  await page.getByRole("button", { name: "Unarchive heap" }).click();
  await expect(page.getByRole("button", { name: "Archive heap" })).toBeVisible();
});

test("the team's root heap follows the team: its name is read-only and it can't be archived", async ({ page }) => {
  await goTo(page, "Settings");
  await expect(page.getByLabel("Heap name")).toHaveCount(0);
  await expect(page.getByLabel("Heap link name")).toHaveCount(0);
  await expect(page.getByText("Follows the team's name. Rename the team to change it.")).toBeVisible();
  await expect(page.getByRole("region", { name: "Parent", exact: true })).toContainText("The team's root heap");
  await expect(page.getByRole("button", { name: "Archive heap" })).toHaveCount(0);
});

test("saving the link name keeps a name being typed beside it", async ({ page }) => {
  await openChildHeap(page);
  await goTo(page, "Settings");
  const name = page.getByLabel("Heap name");
  await name.fill("Allotment");
  const linkName = page.getByLabel("Heap link name");
  await linkName.fill("allotment");
  await page.locator("form").filter({ has: linkName }).getByRole("button", { name: "Save" }).click();
  await expect(page).toHaveURL(/\/heaps\/allotment\/settings$/);
  await expect(linkName).toHaveValue("allotment");
  await expect(name).toHaveValue("Allotment");
});

test("Tags and Parameters are tabs of Settings, and their old paths lead there", async ({ page, heapPath }) => {
  await goTo(page, "Tags");
  await expect(page).toHaveURL(new RegExp(`${heapPath}/settings/tags$`));
  await expect(page.getByLabel("New tag name")).toBeVisible();
  await goTo(page, "Parameters");
  await expect(page).toHaveURL(new RegExp(`${heapPath}/settings/parameters$`));
  await expect(page.getByRole("button", { name: "New parameter" })).toBeVisible();

  await page.goto(`${heapPath}/tags`);
  await expect(page).toHaveURL(new RegExp(`${heapPath}/settings/tags$`));
  await page.goto(`${heapPath}/parameters`);
  await expect(page).toHaveURL(new RegExp(`${heapPath}/settings/parameters$`));
});

test("a tag reads as a row, and its edit button turns it into a form", async ({ page }) => {
  await goTo(page, "Tags");
  await page.getByLabel("New tag name").fill("billing");
  await page.getByLabel("New tag description").fill("Invoices");
  await page.getByRole("button", { name: "Add tag" }).click();
  await expect(page.getByRole("heading", { name: "1 tag" })).toBeVisible();
  await page.getByLabel("New tag name").fill("frontend");
  await page.getByRole("button", { name: "Add tag" }).click();
  await expect(page.getByRole("heading", { name: "2 tags" })).toBeVisible();
  await expect(page.getByText("No description")).toBeVisible();
  await expect(page.getByLabel("Name of tag billing")).toHaveCount(0);

  // Cancel leaves the tag as it was, with focus back on its edit button.
  const edit = page.getByRole("button", { name: "Edit billing" });
  await edit.click();
  await expect(page.getByLabel("Name of tag billing")).toBeFocused();
  await page.getByLabel("Name of tag billing").fill("plans");
  await page.getByRole("button", { name: "Cancel" }).click();
  await expect(page.getByLabel("Name of tag billing")).toHaveCount(0);
  await expect(edit).toBeFocused();

  await edit.click();
  await page.getByLabel("Name of tag billing").fill("billing & plans");
  await page.getByLabel("Description of tag billing").fill("Invoices and plans");
  await page.getByRole("button", { name: "Save" }).click();
  await expect(page.getByRole("button", { name: "Edit billing & plans" })).toBeVisible();
  await expect(page.getByText("Invoices and plans")).toBeVisible();

  // A name another tag has is refused, and the form stays open.
  await page.getByRole("button", { name: "Edit frontend" }).click();
  await page.getByLabel("Name of tag frontend").fill("Billing & Plans");
  await page.getByRole("button", { name: "Save" }).click();
  await expect(page.getByRole("alert")).toHaveText("This heap already has a tag with that name.");
  await expect(page.getByLabel("Name of tag frontend")).toBeVisible();
});

test("Ranking edits the heap's weights and saves them together", async ({ page, heapPath }) => {
  await goTo(page, "Ranking");
  await expect(page).toHaveURL(new RegExp(`${heapPath}/settings/ranking$`));
  const tabs = page.getByRole("navigation", { name: "Settings" });
  await expect(tabs.getByRole("link", { name: "Ranking" })).toHaveAttribute("aria-current", "page");

  // Four built-in factors at 10, so each has a quarter of the total.
  const need = page.getByLabel("Need weight, 0 to 100");
  for (const name of ["Need", "Age", "Deadline", "Value per effort"]) {
    await expect(page.getByLabel(`${name} weight, 0 to 100`)).toHaveValue("10");
  }
  await expect(page.getByText("25%", { exact: true })).toHaveCount(4);
  await expect(page.getByRole("button", { name: "Save weights" })).toHaveCount(0);

  await need.fill("40");
  await expect(page.getByText("was 10", { exact: true })).toBeVisible();
  await expect(page.getByText("1 unsaved")).toBeVisible();
  await expect(page.getByText("57%", { exact: true })).toBeVisible();
  await expect(page.getByText("14%", { exact: true })).toHaveCount(3);

  // Enter in a weight saves, as the button does; the status takes the focus the button had.
  await need.press("Enter");
  const saved = page.getByRole("status").filter({ hasText: "Weights saved." });
  await expect(saved).toBeVisible();
  await expect(saved).toBeFocused();
  await expect(page.getByRole("button", { name: "Save weights" })).toHaveCount(0);
  await expect(page.getByText("was 10", { exact: true })).toHaveCount(0);

  await page.reload();
  await expect(need).toHaveValue("40");

  await goTo(page, "Settings");
  await page.locator("summary", { hasText: "History" }).click();
  await expect(page.getByText("Need weight")).toBeVisible();
});

test("Cancel puts the weights back", async ({ page }) => {
  await goTo(page, "Ranking");
  const need = page.getByLabel("Need weight, 0 to 100");
  const age = page.getByLabel("Age weight, 0 to 100");
  await need.fill("40");
  await age.fill("0");
  await expect(page.getByText("2 unsaved")).toBeVisible();

  await page.getByRole("button", { name: "Cancel" }).click();
  await expect(need).toHaveValue("10");
  await expect(age).toHaveValue("10");
  await expect(page.getByRole("button", { name: "Save weights" })).toHaveCount(0);
  await expect(need).toBeFocused();

  // Escape in a weight does the same, and Reset all to 10 only draws weights back to the default: the Tags weight
  // too, which a new heap starts at 0.
  const tags = page.getByLabel("Tag order weight, 0 to 100");
  await age.fill("30");
  await age.press("Escape");
  await expect(age).toHaveValue("10");
  await expect(tags).toHaveValue("0");
  await age.fill("30");
  await page.getByRole("button", { name: "Reset all to 10" }).click();
  await expect(age).toHaveValue("10");
  await expect(tags).toHaveValue("10");
  await expect(page.getByRole("button", { name: "Reset all to 10" })).toBeDisabled();
  await expect(page.getByText("1 unsaved")).toBeVisible();
  await expect(page.getByRole("button", { name: "Save weights" })).toBeVisible();
});

test("the preview shows how the top of the list would move", async ({ page }) => {
  await addItem(page, "Urgent", { need: "Critical" });
  await addItem(page, "Quick win", { effort: "S", impact: "L" });
  await expectOrder(page, ["Urgent", "Quick win"]);

  await goTo(page, "Ranking");
  const preview = page.getByRole("complementary", { name: "Top of the list" });
  await expect(preview.getByText("Move a weight to see how the top of the list would change.")).toBeVisible();
  await expect(preview.getByRole("listitem")).toHaveText([/Urgent/, /Quick win/]);

  await page.getByLabel("Value per effort weight, 0 to 100").fill("100");
  await expect(preview.getByText("With your changes. Nothing moves until you save.")).toBeVisible();
  await expect(preview.getByRole("listitem")).toHaveText([/Quick win.*↑1/, /Urgent.*↓1/]);
  await expect(preview.getByRole("img", { name: "up 1" })).toBeVisible();
  await expect(preview.getByRole("img", { name: "down 1" })).toBeVisible();

  // Nothing moved in the list itself, until it is saved.
  await goTo(page, "Open");
  await expectOrder(page, ["Urgent", "Quick win"]);
  await goTo(page, "Ranking");
  await page.getByLabel("Value per effort weight, 0 to 100").fill("100");
  await page.getByRole("button", { name: "Save weights" }).click();
  await expect(page.getByRole("status").filter({ hasText: "Weights saved." })).toBeVisible();
  await expect(preview.getByRole("listitem")).toHaveText([/Quick win/, /Urgent/]);
  await expect(preview.getByRole("img")).toHaveCount(0);
  await goTo(page, "Open");
  await expectOrder(page, ["Quick win", "Urgent"]);
});

test("Ranking orders the heap's tags and saves the order with the weights", async ({ page }) => {
  await goTo(page, "Tags");
  for (const [index, name] of ["billing", "docs", "infra"].entries()) {
    await page.getByLabel("New tag name").fill(name);
    await page.getByRole("button", { name: "Add tag" }).click();
    await expect(page.getByRole("heading", { name: index === 0 ? "1 tag" : `${index + 1} tags` })).toBeVisible();
  }

  await goTo(page, "Ranking");
  const card = page.getByRole("region", { name: "Tags" });
  await expect(card.getByText("No tags ranked yet. Add one to start.")).toBeVisible();
  await expect(card.getByText("3 tags not ranked")).toBeVisible();
  const picker = card.getByLabel("Add a tag to the order");
  for (const name of ["billing", "docs", "infra"]) await picker.selectOption({ label: name });
  await expect(card.getByText("Every tag is ranked.")).toBeVisible();

  const order = card.getByRole("list", { name: "Tag order, highest first" }).getByRole("listitem");
  await expect(order).toHaveText([/billing\s*lifts/, /docs\s*as untagged/, /infra\s*holds back/]);
  await expect(card.getByText("Untagged items score the same as #2.")).toBeVisible();
  await expect(card.getByText("Order changed")).toBeVisible();
  await expect(page.getByText("1 unsaved")).toBeVisible();

  // ↑ moves a tag one place and keeps focus on it; at the top its ↑ is off.
  const infraUp = card.getByRole("button", { name: "Move infra up" });
  await infraUp.click();
  await expect(infraUp).toBeFocused();
  await expect(order).toHaveText([/billing/, /infra/, /docs/]);
  await card.getByRole("button", { name: "Move billing down" }).click();
  await expect(order).toHaveText([/infra/, /billing/, /docs/]);
  await expect(card.getByRole("button", { name: "Move infra up" })).toBeDisabled();

  // Remove takes a tag out of the order, back into the picker: a ⋯ menu on a phone.
  if (test.info().project.name === "phone") {
    await card.getByRole("button", { name: "More for docs" }).click();
    await page.getByRole("menuitem", { name: "Remove from the order" }).click();
  } else {
    await card.getByRole("button", { name: "Remove docs from the order" }).click();
  }
  await expect(order).toHaveText([/infra\s*lifts/, /billing\s*holds back/]);
  await expect(card.getByText("Untagged items score between #1 and #2.")).toBeVisible();
  await expect(card.getByText("1 tag not ranked")).toBeVisible();

  await page.getByLabel("Tag order weight, 0 to 100").fill("20");
  await expect(page.getByText("2 unsaved")).toBeVisible();
  await page.getByRole("button", { name: "Save weights" }).click();
  await expect(page.getByRole("status").filter({ hasText: "Weights saved." })).toBeVisible();
  await expect(card.getByText("Order changed")).toHaveCount(0);

  await page.reload();
  await expect(order).toHaveText([/infra/, /billing/]);
  await expect(page.getByLabel("Tag order weight, 0 to 100")).toHaveValue("20");
});

test("General has no Context card, and Context is a tab between General and Tags", async ({ page, heapPath }) => {
  await goTo(page, "Settings");
  await expect(page.getByRole("region", { name: "Context", exact: true })).toHaveCount(0);
  await expect(page.getByRole("region", { name: "Agents" })).toBeVisible();
  const tabs = page.getByRole("navigation", { name: "Settings" });
  await expect(tabs.getByRole("link")).toHaveText(["General", "Context", "Tags", "Parameters", "Ranking"]);
  // Every tab fits the width, on a phone too, down to a 375 px one: none hides past the edge of the bar.
  if (test.info().project.name === "phone") await page.setViewportSize({ width: 375, height: 667 });
  await expect.poll(() => tabs.evaluate((nav) => nav.scrollWidth <= nav.clientWidth)).toBe(true);
  await goTo(page, "Context");
  await expect(page).toHaveURL(new RegExp(`${heapPath}/settings/context$`));
  await expect(tabs.getByRole("link", { name: "Context" })).toHaveAttribute("aria-current", "page");
  await expect(page.getByRole("region", { name: "Context", exact: true })).toBeVisible();
});

test("the context link beside the heap name opens the Context tab in one click, and Back returns to the list", async ({
  page,
  heapPath,
}) => {
  const link = page.getByRole("link", { name: "Heap context" });
  await expect(link).toHaveAttribute("title", "Context");
  await link.click();
  await expect(page).toHaveURL(new RegExp(`${heapPath}/settings/context$`));
  await expect(page.getByRole("region", { name: "Context", exact: true })).toBeVisible();
  // Not on the Settings page itself, on a phone's top bar either: it belongs to the list.
  await expect(link).toHaveCount(0);
  await page.goBack();
  await expect(page).toHaveURL(new RegExp(`${heapPath}$`));
  await expect(link).toBeVisible();
});

test("the context renders as Markdown, and never runs what it holds", async ({ page }) => {
  await goTo(page, "Context");
  const card = page.getByRole("region", { name: "Context", exact: true });
  const edit = card.getByRole("button", { name: "Edit" });
  await edit.click();
  await page
    .getByLabel("Heap context")
    .fill(
      "# Docs\n\nSee **the wiki**.\n\n- one\n- two\n\n[site](https://example.com) <b>raw</b> [x](javascript:alert(1))",
    );
  await card.getByRole("button", { name: "Save" }).click();
  await expect(edit).toBeFocused();
  await expect(card.getByRole("heading", { name: "Docs" })).toBeVisible();
  await expect(card.locator("strong")).toHaveText("the wiki");
  await expect(card.getByRole("listitem")).toHaveText(["one", "two"]);
  await expect(card.getByRole("link", { name: "site" })).toHaveAttribute("target", "_blank");
  await expect(card.locator("b")).toHaveCount(0);
  await expect(card).not.toContainText("<b>");
  await expect(card.getByRole("link", { name: "x" })).toHaveCount(0);
  await expect(card).toContainText("x");
});

test("an archived heap shows the context rendered, without Edit", async ({ page }) => {
  const heapPath = await openChildHeap(page);
  await goTo(page, "Context");
  const card = page.getByRole("region", { name: "Context", exact: true });
  await card.getByRole("button", { name: "Edit" }).click();
  await page.getByLabel("Heap context").fill("Read **me**");
  await card.getByRole("button", { name: "Save" }).click();
  await expect(card.locator("strong")).toHaveText("me");
  await goTo(page, "Settings");
  await page.getByRole("button", { name: "Archive heap" }).click();
  await expect(page.getByRole("status").filter({ hasText: "This heap is archived and read-only." })).toBeVisible();
  await goTo(page, "Context");
  await expect(page).toHaveURL(new RegExp(`${heapPath}/settings/context$`));
  await expect(card.locator("strong")).toHaveText("me");
  await expect(card.getByRole("button", { name: "Edit" })).toHaveCount(0);
});

test("the heap's context is written on the Context tab: Edit, Save, Cancel and clearing it", async ({ page }) => {
  await goTo(page, "Context");
  const card = page.getByRole("region", { name: "Context", exact: true });
  const empty = card.getByText(
    "What the project is, where its repository and docs are, where its work is reviewed and what finishing a piece means.",
  );
  const edit = card.getByRole("button", { name: "Edit" });
  const field = page.getByLabel("Heap context");
  await expect(empty).toBeVisible();

  // The text keeps its line breaks (as a break), and focus goes back to Edit once it is saved.
  await edit.click();
  await expect(field).toBeFocused();
  await fillEditor(field, "Docs are in the wiki.\nWork is reviewed on GitHub.");
  await card.getByRole("button", { name: "Save" }).click();
  await expect(field).toHaveCount(0);
  await expect(edit).toBeFocused();
  const text = card.getByText("Docs are in the wiki.");
  await expect(text).toContainText("Work is reviewed on GitHub.");
  await expect(text.locator("br")).toHaveCount(1);
  await page.reload();
  await expect(card.getByText("Docs are in the wiki.")).toBeVisible();

  // Cancel drops the draft, and Escape does nothing to it.
  await edit.click();
  await expect(field).toHaveText("Docs are in the wiki.\nWork is reviewed on GitHub.", { useInnerText: true });
  await fillEditor(field, "A draft");
  await field.press("Escape");
  await expect(field).toHaveText("A draft");
  await card.getByRole("button", { name: "Cancel" }).click();
  await expect(field).toHaveCount(0);
  await expect(edit).toBeFocused();
  await expect(card.getByText("Docs are in the wiki.")).toBeVisible();

  // Clearing all the text empties it.
  await edit.click();
  await fillEditor(field, "");
  await card.getByRole("button", { name: "Save" }).click();
  await expect(empty).toBeVisible();
  await expect(edit).toBeFocused();
});

test("the heap's links are edited on the Context tab: add, reorder, remove, Save and Cancel", async ({ page }) => {
  await goTo(page, "Context");
  const card = page.getByRole("region", { name: "Links", exact: true });
  const edit = card.getByRole("button", { name: "Edit" });
  await expect(card.getByText("Named links to where this heap's work lives")).toBeVisible();

  // Edit on a heap with no links opens with no rows and focus on "Add a link".
  await edit.click();
  await expect(card.getByRole("button", { name: "Add a link" })).toBeFocused();
  await card.getByRole("button", { name: "Add a link" }).click();
  await expect(card.getByLabel("Link 1 name")).toBeFocused();
  await card.getByLabel("Link 1 name").fill("Docs");
  await card.getByLabel("Link 1 address").fill("https://example.com/docs");
  await card.getByRole("button", { name: "Add a link" }).click();
  await expect(card.getByLabel("Link 2 name")).toBeFocused();
  await card.getByLabel("Link 2 name").fill("Repo");
  await card.getByLabel("Link 2 address").fill("https://example.com/repo");
  await card.getByRole("button", { name: "Move link 2 up" }).click();
  await expect(card.getByLabel("Link 1 name")).toHaveValue("Repo");
  await card.getByRole("button", { name: "Save" }).click();
  await expect(edit).toBeFocused();
  const links = card.getByRole("link");
  await expect(links).toHaveText(["Repo", "Docs"]);
  await expect(links.first()).toHaveAttribute("href", "https://example.com/repo");
  await expect(links.first()).toHaveAttribute("target", "_blank");

  // An address without a scheme is refused in the card's own words; the form stays, and fixing it saves.
  await edit.click();
  await card.getByLabel("Link 2 address").fill("github.com/x/y");
  await card.getByRole("button", { name: "Save" }).click();
  await expect(card.getByRole("alert")).toHaveText("An address must start with https:// or http://.");
  await card.getByLabel("Link 2 address").fill("https://github.com/x/y");
  await card.getByRole("button", { name: "Save" }).click();
  await expect(edit).toBeFocused();
  await expect(links.last()).toHaveAttribute("href", "https://github.com/x/y");

  // Remove moves focus to the next row's name; Save keeps the one left.
  await edit.click();
  await card.getByRole("button", { name: "Remove link 1" }).click();
  await expect(card.getByLabel("Link 1 name")).toHaveValue("Docs");
  await expect(card.getByLabel("Link 1 name")).toBeFocused();
  await card.getByRole("button", { name: "Save" }).click();
  await expect(links).toHaveText(["Docs"]);

  // Cancel drops the draft.
  await edit.click();
  await card.getByRole("button", { name: "Add a link" }).click();
  await card.getByRole("button", { name: "Cancel" }).click();
  await expect(edit).toBeFocused();
  await expect(links).toHaveText(["Docs"]);
});

test("a context saved by someone else meanwhile is shown above the draft, which a second Save then saves", async ({
  page,
  heapPath,
}) => {
  await goTo(page, "Context");
  const card = page.getByRole("region", { name: "Context", exact: true });
  const field = page.getByLabel("Heap context");
  await card.getByRole("button", { name: "Edit" }).click();
  await fillEditor(field, "My version");

  // Another member saves a context while the form is open, through the API with the page's session.
  const url = `/api/v1${heapPath}`;
  const current = await page.request.get(url);
  expect(current.ok()).toBe(true);
  const { version } = await current.json();
  const patched = await page.request.patch(url, {
    headers: { "x-csrf-protection": "1", "If-Match": `"${version}"` },
    data: { context: "Their version" },
  });
  expect(patched.ok()).toBe(true);

  await card.getByRole("button", { name: "Save" }).click();
  await expect(card.getByRole("heading", { name: "Saved meanwhile" })).toBeVisible();
  await expect(card.getByText("Their version", { exact: true })).toBeVisible();
  await expect(field).toHaveText("My version");
  await expect(card.getByRole("alert")).toContainText("Someone else changed the context while you were editing.");

  // The second Save replaces theirs with the draft.
  await card.getByRole("button", { name: "Save" }).click();
  await expect(field).toHaveCount(0);
  await expect(card.getByText("My version", { exact: true })).toBeVisible();
  await expect(card.getByText("Their version")).toHaveCount(0);
});

test("the default heap is where / opens, until it is cleared or archived", async ({ page, heapPath }) => {
  await addHeaps(page, ["Zeta"]);
  const zeta = heapPath.replace(/[^/]+$/, "zeta");
  await page.goto(`${zeta}/settings`);

  const setDefault = page.getByRole("button", { name: "Make this my default heap" });
  await setDefault.click();
  await expect(page.getByText("This is your default heap: Upheap opens on it while it's active.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Clear" })).toBeFocused();
  await page.goto("./");
  await expect(page).toHaveURL(new RegExp(`${zeta}$`));

  await page.goto(`${zeta}/settings`);
  await page.getByRole("button", { name: "Clear" }).click();
  await expect(page.getByRole("button", { name: "Make this my default heap" })).toBeVisible();
  await page.goto("./");
  await expect(page).toHaveURL(new RegExp(`${heapPath}$`));

  await page.goto(`${zeta}/settings`);
  await page.getByRole("button", { name: "Make this my default heap" }).click();
  await expect(page.getByRole("button", { name: "Clear" })).toBeVisible();
  await page.getByRole("button", { name: "Archive heap" }).click();
  await expect(page.getByRole("status").filter({ hasText: "This heap is archived and read-only." })).toBeVisible();
  await page.goto("./");
  await expect(page).toHaveURL(new RegExp(`${heapPath}$`));
});
