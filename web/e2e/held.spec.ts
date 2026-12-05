// Items a teammate's agent holds (ux.md, The list §14 and The item §15): the row and the item say whose agent has it
// and since when, everything reads without controls, and Take back asks inline. Nothing in the web app runs a turn, so
// the teammate sends through the API from a context of his own. Server build only.
import type { Browser, Page, TestInfo } from "@playwright/test";

import { expect, fillEditor, isPhone, itemPane, PASSWORD, row, test, uniqueUser } from "./fixtures";

const headers = { "x-csrf-protection": "1" };
const TITLE = "Rotate the certs";

/**
 * A team and a heap the page's user owns, with Ben Kowalski a member of it who has sent an item there. With `later`,
 * the item is added and `send` sends it as Ben when called.
 */
async function heldByBen(page: Page, browser: Browser, testInfo: TestInfo, later = false) {
  const created = await page.request.post("/api/v1/teams", {
    headers,
    data: { name: "Acme", slug: `t-${crypto.randomUUID().slice(0, 8)}` },
  });
  expect(created.status()).toBe(201);
  const { slug } = (await created.json()) as { slug: string };
  const heap = await page.request.post(`/api/v1/teams/${slug}/heaps`, { headers, data: { name: "Roadmap" } });
  expect(heap.status()).toBe(201);
  const { slug: heapSlug } = (await heap.json()) as { slug: string };
  const heapPath = `/teams/${slug}/heaps/${heapSlug}`;

  const context = await browser.newContext(testInfo.project.use);
  const registered = await context.request.post("/api/v1/auth/register", {
    headers,
    data: { ...uniqueUser(), display_name: "Ben Kowalski", password: PASSWORD },
  });
  expect(registered.status()).toBe(201);
  const { id } = (await registered.json()) as { id: string };
  const added = await page.request.post(`/api/v1/teams/${slug}/members`, { headers, data: { user_id: id } });
  expect(added.ok()).toBe(true);

  const item = await page.request.post(`/api/v1${heapPath}/items`, {
    headers,
    data: { title: TITLE, need: "expected" },
  });
  expect(item.status()).toBe(201);
  const { key } = (await item.json()) as { key: string };
  const send = async () => {
    const sent = await context.request.post(`/api/v1${heapPath}/items/${key}/turn`, {
      headers,
      data: { reach: "one", accept_heap: true },
    });
    expect(sent.status()).toBe(201);
    await context.close();
  };
  if (!later) await send();
  return { heapPath, key, send };
}

test("a teammate's held item says whose agent has it, in the row and in the item, with no controls", async ({
  page,
  browser,
}, testInfo) => {
  const { heapPath, key } = await heldByBen(page, browser, testInfo);
  await page.goto(heapPath);

  const link = page.getByRole("link", {
    name: new RegExp(`^${TITLE}\\s*, with Ben Kowalski's agent, queued, going to .+$`),
  });
  const held = page.getByRole("listitem").filter({ has: link });
  await expect(link).toBeVisible();
  await expect(held.getByRole("button")).toHaveCount(0);
  if (isPhone(page)) {
    await expect(held.getByText("BK").locator("visible=true")).toBeVisible();
  } else {
    const mark = held.locator("a[title^='With Ben Kowalski']");
    await expect(mark).toHaveAttribute("title", /^With Ben Kowalski's agent, queued · going to: .+$/);
    await expect(mark).toContainText("BK");
  }

  await page.goto(`${heapPath}/items/${key}`);
  const pane = itemPane(page);
  const banner = pane.getByRole("region", { name: "Who holds it" });
  await expect(banner).toHaveText(
    /^Waits for Ben Kowalski's agent since .+\. No run has taken it yet\. Only Ben Kowalski can change it until the turn ends\.Take back$/,
  );
  const chip = pane.getByRole("button", { name: /^Who has it: Ben Kowalski's agent · to .+$/ });
  await chip.click();
  // The banner holds Take back; the popover only says who has it.
  const who = page.getByRole("dialog", { name: "Who has it", exact: true });
  await expect(who).toContainText("With Ben Kowalski's agent since");
  await expect(who.getByRole("button", { name: "Take back", exact: true })).toHaveCount(0);
  await page.keyboard.press("Escape");
  await expect(who).toHaveCount(0);
  await expect(pane.getByLabel("Title", { exact: true })).toBeDisabled();
  await expect(pane.getByLabel("Add a comment")).toHaveCount(0);
  await expect(pane.getByRole("button", { name: "Add a step" })).toHaveCount(0);
  await expect(pane.getByRole("button", { name: "Send to an agent", exact: true })).toHaveCount(0);
});

test("taking back a teammate's item asks inline, then the item is mine to change", async ({
  page,
  browser,
}, testInfo) => {
  const { heapPath, key } = await heldByBen(page, browser, testInfo);
  await page.goto(`${heapPath}/items/${key}`);
  const pane = itemPane(page);
  const banner = pane.getByRole("region", { name: "Who holds it" });

  await banner.getByRole("button", { name: "Take back", exact: true }).click();
  const ask = banner.getByRole("alertdialog");
  await expect(ask).toContainText(
    "Take it back from Ben Kowalski's agent? Its run stops and the questions it asked are withdrawn.",
  );
  await ask.getByRole("button", { name: "Take back", exact: true }).click();

  // Only the server's answer removes the banner and enables the fields.
  await expect(banner).toHaveCount(0);
  await expect(pane.getByLabel("Title", { exact: true })).toBeEnabled();
  await expect(pane.getByRole("button", { name: "Send to an agent", exact: true })).toBeVisible();

  const comments = pane.getByRole("region", { name: "Comments", exact: true });
  await fillEditor(comments.getByLabel("Add a comment"), "Use the internal CA.");
  await comments.getByRole("button", { name: "Comment", exact: true }).click();
  await expect(comments.getByRole("listitem")).toContainText("Use the internal CA.");

  await page.goto(heapPath);
  await expect(row(page, TITLE).getByRole("button", { name: `Start ${TITLE}` })).toBeVisible();
});

test("a save refused because a teammate's agent took the item meanwhile says so, and the item reloads as held", async ({
  page,
  browser,
}, testInfo) => {
  const { heapPath, key, send } = await heldByBen(page, browser, testInfo, true);
  await page.goto(`${heapPath}/items/${key}`);
  const pane = itemPane(page);
  const title = pane.getByLabel("Title", { exact: true });
  await expect(title).toBeEnabled();

  // Ben's agent takes it after the page loaded, so the page still shows it as editable.
  await send();
  await title.fill("Rotate the certs today");
  await title.press("Enter");

  await expect(pane.getByRole("alert").filter({ hasText: "agent has this item" })).toHaveText(
    "Ben Kowalski's agent has this item.",
  );
  await expect(pane.getByRole("region", { name: "Who holds it" })).toBeVisible();
  await expect(title).toBeDisabled();
  await expect(title).toHaveValue(TITLE);
});

test("a send refused because a teammate's agent took the item meanwhile says so, and the item reloads as held", async ({
  page,
  browser,
}, testInfo) => {
  const { heapPath, key, send } = await heldByBen(page, browser, testInfo, true);
  await page.goto(`${heapPath}/items/${key}`);
  const pane = itemPane(page);
  await expect(pane.getByLabel("Title", { exact: true })).toBeEnabled();

  await send();
  await pane.getByRole("button", { name: "Send to an agent", exact: true }).click();
  const form = page.getByRole("dialog", { name: "Send to an agent", exact: true });
  await form.getByRole("button", { name: "Send", exact: true }).click();

  // The banner shows once the refused send has fetched the item again, which also closes the form.
  await expect(pane.getByRole("region", { name: "Who holds it" })).toBeVisible();
  await expect(pane.getByLabel("Title", { exact: true })).toBeDisabled();
  await expect(form).toHaveCount(0);
});
