// What the golden-path tests share: a fresh heap per test, and ways to find and add items as a user would.
import { expect, test as base, type Locator, type Page } from "@playwright/test";

type Size = "S" | "M" | "L" | "XL";

export const test = base.extend<{ heapPath: string; cspViolations: string[] }>({
  /**
   * The emulated tablet and phone report a touch point but have no on-screen keyboard. On a touch device React Aria
   * keeps a dialog or popover clipped away until the keyboard its text field may open has opened, and with none to
   * come it waits its whole timeout (600 ms), so the first click into each overlay found only `<body>` and backed off.
   * No touch point tells it there is no keyboard to wait for. Nothing else reads it: React Aria's iPad check wants more
   * than one, the app goes by `(pointer: coarse)`, and touch events come from `hasTouch`.
   */
  context: async ({ context }, use) => {
    await context.addInitScript(() => Object.defineProperty(Navigator.prototype, "maxTouchPoints", { get: () => 0 }));
    await use(context);
  },
  /**
   * The console errors about the server's Content-Security-Policy that the test's pages log. The policy is part of the
   * app, so a test fails if it blocked anything, unless the test provoked it and cleared the list.
   */
  cspViolations: [
    async ({ context }, use) => {
      const violations: string[] = [];
      const collect = (page: Page) =>
        page.on("console", (message) => {
          if (message.type() === "error" && message.text().includes("Content Security Policy")) {
            violations.push(message.text());
          }
        });
      context.pages().forEach(collect);
      context.on("page", collect);
      await use(violations);
      expect(violations).toEqual([]);
    },
    { auto: true },
  ],
  /**
   * Opens a heap of the test's own: a new account's personal heap, which registering through the API signs the page
   * in to (the sign-up form has its own test). So tests can run in parallel. Automatic, so a test that doesn't need
   * the heap's path gets its heap too.
   */
  heapPath: [
    async ({ page }, use) => {
      await registerThroughApi(page);
      await page.goto("./");
      await expect(page).toHaveURL(HEAP_URL);
      const heapPath = new URL(page.url()).pathname;
      // A send is refused in a heap outside the account's agent heaps, so the test's own heap is among them.
      await addToAgentHeaps(page, heapPath);
      await use(heapPath);
    },
    { auto: true },
  ],
});

export { expect };

/** A heap's address: `/teams/{team}/heaps/{heap}`. */
export const HEAP_URL = /\/teams\/[^/]+\/heaps\/[^/]+$/;

/** An email and username no other test uses, also across repeats and parallel workers. */
export function uniqueUser() {
  const id = crypto.randomUUID().replaceAll("-", "");
  return { email: `e2e-${id}@example.test`, username: `e2e-${id.slice(0, 20)}` };
}

/** The password every account the tests register has. */
export const PASSWORD = "a long test password";

/**
 * Registers a new account through the API, which signs the page in to it. Returns its email and
 * username; the password is `PASSWORD`.
 */
export async function registerThroughApi(page: Page) {
  const user = uniqueUser();
  const registered = await page.request.post("/api/v1/auth/register", {
    headers: { "x-csrf-protection": "1" },
    data: { ...user, display_name: "Tester", password: PASSWORD },
  });
  expect(registered.status()).toBe(201);
  return user;
}

/**
 * The list row of the item titled `title`. The row's link is named by the title and then what a screen reader hears
 * after it (", task", ", blocked", ", with an agent"), so those may follow.
 */
export const row = (page: Page, title: string): Locator =>
  page.getByRole("listitem").filter({ has: page.getByRole("link", { name: rowLinkName(title) }) });

/** The name of a row's link: the title, then what a screen reader hears after it, which Chrome starts with a space. */
const rowLinkName = (title: string) => new RegExp(`^${escapeRegExp(title)}(\\s*, .+)?$`);

/** The open item: a pane beside the list, a panel over it or a sheet, by the width. */
export const itemPane = (page: Page): Locator => page.getByRole("region", { name: "Item", exact: true });

/** Opens the item titled `title` from its row. */
export async function openItem(page: Page, title: string) {
  await row(page, title)
    .getByRole("link", { name: rowLinkName(title) })
    .click();
  await expect(itemPane(page).getByLabel("Title", { exact: true })).toHaveValue(title);
}

/** Opens the open item's History, which starts collapsed, and returns its region. */
export async function openHistory(page: Page): Promise<Locator> {
  const history = itemPane(page).getByRole("region", { name: "History", exact: true });
  await history.locator("summary", { hasText: "History" }).click();
  await expect(history.locator("details")).toHaveAttribute("open");
  return history;
}

/** Makes the open item, a note, a task through its More menu, answering the question that asks. */
export async function makeTask(page: Page, title: string) {
  await moreEntry(page, await openMore(page), "Make it a task…").click();
  await page
    .getByRole("alertdialog", { name: `Make “${title}” a task?` })
    .getByRole("button", { name: "Make it a task" })
    .click();
  await expect(itemPane(page).getByRole("region", { name: "Steps" })).toBeVisible();
}

/** Closes the open item with its ✕. */
export async function closeItem(page: Page) {
  await itemPane(page).getByRole("button", { name: "Close", exact: true }).click();
  await expect(itemPane(page)).toHaveCount(0);
}

/** The item's field `name` (Need, Effort, Impact, Due, Date, Tags or a parameter) as a button holding its value. */
export const fieldButton = (page: Page, name: string): Locator =>
  itemPane(page).getByRole("button", { name: new RegExp(`^${name}: `) });

/**
 * Opens the editor of the open item's field `name`: a popover under its value on a tablet or wide screen, a sheet on a
 * phone, both a dialog named for the field. Returns it.
 */
export async function field(page: Page, name: string): Promise<Locator> {
  // The fields show once the item has loaded.
  await expect(itemPane(page).getByLabel("Title", { exact: true })).toBeVisible();
  await fieldButton(page, name).click();
  const editor = page.getByRole("dialog", { name, exact: true });
  await expect(editor).toBeVisible();
  return editor;
}

/** Closes the popover or sheet a field opened, if one is still open. */
export async function closeField(page: Page) {
  const editor = page.getByRole("dialog").filter({ has: page.getByRole("heading") });
  if ((await editor.count()) > 0) {
    await editor.getByRole("button", { name: "Close", exact: true }).click();
    await expect(editor).toHaveCount(0);
  }
}

/**
 * Picks `option` in the item's radio group `group`: a size, a need, a parameter's option, a due choice. Returns the
 * editor it was picked in, which closes itself once a choice is the whole job.
 */
export async function pick(page: Page, group: string, option: string): Promise<Locator> {
  const editor = await field(page, group);
  await editor
    .getByRole("radiogroup", { name: group, exact: true })
    .getByRole("radio", { name: option, exact: true })
    .click();
  return editor;
}

/**
 * Replaces the text of a Markdown editor. Playwright's `fill` selects the text through the DOM, which CodeMirror's
 * Android input handling (the phone project's user agent) overrides with its own selection, so the new text would land
 * after the old; selecting all with the editor's own key first makes both agree.
 */
export async function fillEditor(field: Locator, text: string) {
  await field.press("ControlOrMeta+a");
  await field.fill(text);
}

/**
 * Opens the open item's context for editing: Edit (or Add) swaps the text for the editor in place on a tablet or wide
 * screen, and opens a sheet on a phone. Returns the editor.
 */
export async function editContext(page: Page): Promise<Locator> {
  await expect(itemPane(page).getByLabel("Title", { exact: true })).toBeVisible();
  await itemPane(page)
    .getByRole("button", { name: /^(Edit|Add) context$/ })
    .click();
  const scope = isPhone(page) ? page.getByRole("dialog", { name: "Context", exact: true }) : itemPane(page);
  const area = scope.getByRole("textbox", { name: "Context", exact: true });
  await expect(area).toBeFocused();
  return area;
}

/**
 * Saves the context `editContext` opened and waits for the text to show: Save, in the pane or in the phone's sheet,
 * which puts the text back. The rendered text is what only the server's answer has.
 */
export async function saveContext(page: Page, text: string) {
  const scope = isPhone(page) ? page.getByRole("dialog", { name: "Context", exact: true }) : itemPane(page);
  await scope.getByRole("button", { name: "Save", exact: true }).click();
  await expect(itemPane(page).getByRole("region", { name: "Context", exact: true })).toContainText(text);
}

/** Opens the item pane's ⋯ and returns the menu on a tablet or wide screen, the sheet on a phone. */
export async function openMore(page: Page): Promise<Locator> {
  await itemPane(page)
    .getByRole("group", { name: "State", exact: true })
    .getByRole("button", { name: "More", exact: true })
    .click();
  const more = isPhone(page)
    ? page.getByRole("dialog", { name: "More", exact: true })
    : page.getByRole("menu", { name: "More" });
  await expect(more).toBeVisible();
  return more;
}

/** An entry of the ⋯ opened by `openMore`: a menu item on a tablet or wide screen, a button in the sheet on a phone. */
export const moreEntry = (page: Page, more: Locator, name: string): Locator =>
  isPhone(page) ? more.getByRole("button", { name, exact: true }) : more.getByRole("menuitem", { name, exact: true });

/**
 * Presses the item pane's state button `label`: the main button (`from` "main": Start, Done, Unblock, Reopen) or an
 * entry of ⋯ (`from` "more": Block, Done, Won't do, Back to open). The caller says which, as which one the item offers
 * isn't something to look up once and hope.
 */
export async function changeState(page: Page, label: string, from: "main" | "more") {
  if (from === "main") {
    await itemPane(page)
      .getByRole("group", { name: "State", exact: true })
      .getByRole("button", { name: label, exact: true })
      .click();
    return;
  }
  await moreEntry(page, await openMore(page), label).click();
}

/** Expects the rows of the open list to show these titles, in this order. */
export async function expectOrder(page: Page, titles: string[]) {
  await expect(page.locator("main [data-row-link]")).toHaveText(
    titles.map((title) => new RegExp(`^${escapeRegExp(title)}(,|$)`)),
  );
}

const escapeRegExp = (text: string) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

/** Drags from `at` (the middle by default) across the width of `target` by `dx`, `dy`, in steps, as a finger would. */
export async function drag(page: Page, target: Locator, dx: number, dy: number, at = 0.5) {
  // Waits until it's still, as the phone's sheet slides up as it opens.
  await target.click({ trial: true, position: { x: ((await target.boundingBox())?.width ?? 0) * at, y: 8 } });
  const box = await target.boundingBox();
  if (!box) throw new Error("Nothing to drag");
  const x = box.x + box.width * at;
  const y = box.y + box.height / 2;
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x + dx, y + dy, { steps: 12 });
  await page.mouse.up();
}

/**
 * Marks an open item done from its list row: a swipe right on a touch screen, the row's Done button with a mouse
 * (ux.md, The list).
 */
export async function markDoneFromList(page: Page, title: string, from: Locator = row(page, title)) {
  const touch = await page.evaluate(() => window.matchMedia("(pointer: coarse)").matches);
  if (touch) {
    // From the left of the row, clear of an item panel over its right. A row that was swiped and sprang back (the
    // question to take an item back from an agent was cancelled) isn't under the finger until it is still.
    await expect
      .poll(() =>
        from.locator('[class~="group/row"]').evaluate((el) => new DOMMatrix(getComputedStyle(el).transform).m41),
      )
      .toBeLessThan(1);
    await drag(page, from, 200, 0, 0.2);
  } else {
    await from.getByRole("button", { name: `Mark ${title} done` }).click();
  }
}

/** A need as the Add dialog and the item pane name it. */
export type Need = "Idea" | "Nice to have" | "Expected" | "Critical";

/** The Add dialog, open over the page. Its name goes on with the heap the item goes into. */
export const addDialog = (page: Page): Locator => page.getByRole("dialog", { name: /^Add an item to / });

/** Whether the page is as wide as a phone, where the Add dialog is a sheet of chips. */
export const isPhone = (page: Page) => (page.viewportSize()?.width ?? 0) < 640;

/**
 * Picks `size` for the Add dialog's `field`: among its buttons, or on a phone from the sheet its chip opens. Picking
 * the size it has clears it.
 */
export async function pickSize(page: Page, field: "Effort" | "Impact", size: Size) {
  const dialog = addDialog(page);
  if (isPhone(page)) {
    await dialog.getByRole("button", { name: new RegExp(`^${field} `) }).click();
    const sheet = page.getByRole("dialog", { name: field, exact: true });
    await sheet.getByRole("radio", { name: size, exact: true }).click();
    await expect(sheet).toHaveCount(0);
  } else {
    await dialog.getByRole("radiogroup", { name: field }).getByRole("radio", { name: size, exact: true }).click();
  }
}

/** Expects the Add dialog's `field` to have `size`, or with `null` no size. */
export async function expectSize(page: Page, field: "Effort" | "Impact", size: Size | null) {
  const dialog = addDialog(page);
  if (isPhone(page)) {
    await expect(dialog.getByRole("button", { name: `${field} ${size ?? "not set"}`, exact: true })).toBeVisible();
  } else if (size) {
    await expect(
      dialog.getByRole("radiogroup", { name: field }).getByRole("radio", { name: size, exact: true }),
    ).toBeChecked();
  } else {
    await expect(dialog.getByRole("radiogroup", { name: field }).getByRole("radio", { checked: true })).toHaveCount(0);
  }
}

/**
 * Adds an item through the Add dialog, as expected unless `need` says otherwise. With `listed`, the default, the page
 * is the open list, and the new row shows there. Add another must be off, as it is unless a test ticks it.
 */
export async function addItem(
  page: Page,
  title: string,
  fields: { need?: Need; effort?: Size; impact?: Size } = {},
  { listed = true }: { listed?: boolean } = {},
) {
  await page.getByRole("button", { name: "Add item", exact: true }).click();
  const dialog = addDialog(page);
  await dialog.getByLabel("Title").fill(title);
  await dialog
    .getByRole("radiogroup", { name: "Need" })
    .getByRole("radio", { name: fields.need ?? "Expected", exact: true })
    .click();
  if (fields.effort) await pickSize(page, "Effort", fields.effort);
  if (fields.impact) await pickSize(page, "Impact", fields.impact);
  await dialog.getByLabel("Title").press("Enter");
  await expect(dialog).toHaveCount(0);
  if (listed) await expect(row(page, title)).toBeVisible();
}

/** Expects the page to be no wider than the screen: nothing on it makes it scroll sideways. */
export async function expectFitsWidth(page: Page, name: string) {
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  expect(overflow, `${name} scrolls sideways`).toBeLessThanOrEqual(0);
}

/** A page the app's navigation leads to. Context, Tags, Parameters and Ranking are tabs of the heap's Settings. */
export type AppPage =
  "Open" | "Closed" | "Activity" | "Settings" | "Context" | "Tags" | "Parameters" | "Ranking" | "Account" | "Accounts";

/**
 * Goes to one of the app's pages through its navigation, wherever the layout puts it: the sidebar on a wide screen,
 * the rail on a tablet, and on a phone the bottom tabs or their More menu. Context, Tags, Parameters and Ranking go through
 * Settings.
 */
export async function goTo(page: Page, name: AppPage) {
  // `isVisible` doesn't wait, and right after `page.goto` the navigation may not have rendered yet, which would take
  // the phone's More path on any width. So wait first for one of the controls the choice depends on to show.
  const more = page.getByRole("navigation", { name: "Heap views" }).getByRole("button", { name: "More" });
  if (name === "Context" || name === "Tags" || name === "Parameters" || name === "Ranking") {
    const tab = page.getByRole("navigation", { name: "Settings" }).getByRole("link", { name, exact: true });
    const settings = page.getByRole("link", { name: "Settings", exact: true });
    await expect(tab.or(settings).or(more).filter({ visible: true }).first()).toBeVisible();
    if (!(await tab.isVisible())) await goTo(page, "Settings");
    await tab.click();
    return;
  }
  const link = page.getByRole("link", { name, exact: true });
  await expect(link.or(more).filter({ visible: true }).first()).toBeVisible();
  if (await link.isVisible()) {
    await link.click();
  } else {
    await openTabsMore(page);
    // A row may carry a note after its name, such as the account's username.
    await page
      .getByRole("navigation", { name: "More" })
      .getByRole("link", { name: new RegExp(`^${name}( |$)`) })
      .click();
  }
}

/**
 * Adds a parameter on the Parameters tab, through its New parameter form, with `options` highest priority first, and
 * waits for its card.
 */
export async function addParameter(page: Page, name: string, weight: number, options: string[]) {
  await goTo(page, "Parameters");
  await page.getByRole("button", { name: "New parameter" }).click();
  await page.getByLabel("New parameter name").fill(name);
  await page.getByLabel("Weight of the new parameter").fill(String(weight));
  await page.getByLabel(/^Options of the new parameter/).fill(options.join("\n"));
  await page.getByRole("button", { name: "Add parameter" }).click();
  await expect(page.getByRole("heading", { name, exact: true })).toBeVisible();
}

/** Opens More from the phone's tabs. */
async function openTabsMore(page: Page) {
  await page.getByRole("navigation", { name: "Heap views" }).getByRole("button", { name: "More" }).click();
}

/** Signs out from the Account page, reached through the navigation at any width. */
export async function signOut(page: Page) {
  await goTo(page, "Account");
  await page.getByRole("main").getByRole("button", { name: "Sign out", exact: true }).click();
}

/** The calendar day `days` from today, in the browser's timezone (UTC, as the config sets it). */
export const dayFromToday = (days: number) => new Date(Date.now() + days * 86_400_000).toISOString().slice(0, 10);

/**
 * Adds heaps named `names` to the team of the heap on screen, through the API, and returns to that heap, reloaded so
 * the switcher lists them.
 */
export async function addHeaps(page: Page, names: string[]) {
  const start = new URL(page.url()).pathname;
  const team = /\/teams\/([^/]+)\//.exec(start)?.[1];
  if (!team) throw new Error(`not on a heap: ${start}`);
  for (const name of names) {
    const created = await page.request.post(`/api/v1/teams/${team}/heaps`, {
      headers: { "x-csrf-protection": "1" },
      data: { name },
    });
    expect(created.status()).toBe(201);
  }
  await page.goto(start);
  await expect(page).toHaveURL(HEAP_URL);
}

/**
 * Makes a heap called `name` under the root heap of the team the page is on, among the account's agent heaps, opens it
 * and returns its path. For tests that rename or archive the heap, which the team's root heap can't be.
 */
export async function openChildHeap(page: Page, name = "Work") {
  const start = new URL(page.url()).pathname;
  const team = /\/teams\/([^/]+)\//.exec(start)?.[1];
  if (!team) throw new Error(`not on a heap: ${start}`);
  const created = await page.request.post(`/api/v1/teams/${team}/heaps`, {
    headers: { "x-csrf-protection": "1" },
    data: { name },
  });
  expect(created.status()).toBe(201);
  const heap: { slug: string } = await created.json();
  const path = `/teams/${team}/heaps/${heap.slug}`;
  await addToAgentHeaps(page, path);
  await page.goto(path);
  await expect(page).toHaveURL(HEAP_URL);
  return path;
}

/** Creates a team from the Teams page and waits for its page. */
export async function createTeam(page: Page, name: string, linkName?: string) {
  await page.goto("/teams");
  await page.getByRole("button", { name: "+ Create team" }).click();
  await page.getByLabel("Name", { exact: true }).fill(name);
  if (linkName) await page.getByLabel("Link name").fill(linkName);
  await page.getByRole("button", { name: "Create", exact: true }).click();
  await expect(page.getByRole("heading", { name, level: 1 })).toBeVisible();
}

/** In the heap at `path`, makes the heap tag `name` through the item's Tags field and puts it on a new item `title`. */
export async function heapTagOnNewItem(page: Page, path: string, title: string, name: string) {
  await page.goto(path);
  await addItem(page, title);
  await openItem(page, title);
  await fieldButton(page, "Tags").click();
  await itemPane(page).getByRole("combobox", { name: "Add a tag" }).fill(name);
  await page.getByRole("option", { name: `Create heap tag “${name}”` }).click();
  await expect(itemPane(page).getByRole("button", { name: `Remove tag ${name}` })).toBeVisible();
  await closeItem(page);
}

const apiHeaders = { "x-csrf-protection": "1" };

/** Adds the heap to the account's agent heaps, so a claim that names it finds the turns the account sent there. */
export async function addToAgentHeaps(page: Page, heapPath: string) {
  const added = await page.request.put(`/api/v1${heapPath}/agent`, { headers: apiHeaders });
  expect(added.status()).toBe(200);
}

/** Adds a note through the API and returns its key and its address in the API. */
export async function seed(page: Page, heapPath: string, title: string, sendToAgent = false) {
  const created = await page.request.post(`/api/v1${heapPath}/items`, {
    headers: apiHeaders,
    data: { title, need: "expected" },
  });
  expect(created.status()).toBe(201);
  const { key, id } = await created.json();
  const item = `/api/v1${heapPath}/items/${key}`;
  if (sendToAgent) {
    const sent = await page.request.post(`${item}/turn`, {
      headers: apiHeaders,
      data: { reach: "one", line: "Use the new CA." },
    });
    expect(sent.status()).toBe(201);
  }
  return { key, id, item };
}
