// A document's Show changes view: the version on screen against an older one, each block marked in place. Published
// through the API as the CLI does. Server build only.
import { expect, isPhone, test } from "./fixtures";

const headers = { "x-csrf-protection": "1" };

const STEADY = ["Steady one.", "Steady two.", "Steady three.", "Steady four."];
const FLOW = (start: string, end: string) =>
  ["```mermaid", "flowchart LR", `  A[${start}] --> B[${end}]`, "```"].join("\n");
const SOURCE_V2 = [
  "We will rotate the staging certificates on Monday morning before the team standup.",
  ...STEADY,
  "This paragraph goes away in the next version.",
  "Steady five.",
  FLOW("Start", "End"),
  "Steady six.",
  "",
].join("\n\n");
const SOURCE_V3 = [
  "We will rotate the staging certificates on Tuesday morning before the team standup.",
  ...STEADY,
  "Steady five.",
  FLOW("Begin", "Finish"),
  "Steady six.",
  "A brand new paragraph about the rollback.",
  "",
].join("\n\n");

test("the document page shows the changes since an older version, block by block", async ({ page, heapPath }) => {
  const created = await page.request.post(`/api/v1${heapPath}/items`, {
    headers,
    data: { title: "Rotate the certs", need: "expected" },
  });
  const { key } = (await created.json()) as { key: string };
  const documents = `/api/v1${heapPath}/items/${key}/documents`;
  const first = await page.request.post(documents, {
    headers,
    data: { title: "The rollout plan", source: "Only a start.\n" },
  });
  expect(first.status()).toBe(201);
  for (const [title, source] of [
    ["The rollout plan", SOURCE_V2],
    ["The rollout plan, final", SOURCE_V3],
  ]) {
    const published = await page.request.post(`${documents}/1/versions`, { headers, data: { title, source } });
    expect(published.status()).toBe(201);
  }
  const address = `${heapPath}/items/${key}/d1`;
  const row = (text: string) => page.locator("[data-diff-row]").filter({ hasText: text });

  // Turning it on adds `from`, and the page marks each kind of change.
  await page.goto(address);
  // The switch's own input is a hidden one, so the label takes the click, as a person's does.
  const label = page.locator("label").filter({ hasText: "Show changes" });
  await label.click();
  await expect(page).toHaveURL(/\?from=2$/);
  await expect(page.getByText("since v2 · Title changed")).toHaveText(
    "+1  −1  ~2 since v2 · Title changed from “The rollout plan”",
  );

  const added = row("A brand new paragraph");
  await expect(added.locator("span[aria-hidden='true']").first()).toHaveText("+");
  await expect(added.getByText("added", { exact: true })).toHaveCount(1);
  const removed = row("goes away");
  await expect(removed.getByText("goes away")).toHaveCSS("text-decoration-line", "line-through");
  const edited = row("rotate the staging certificates");
  await expect(edited.locator("ins")).toContainText("Tuesday");
  await expect(edited.locator("del")).toContainText("Monday");

  // The unchanged run folds, and unfolding it shows the hidden block and focuses it.
  await expect(row("Steady two.")).toHaveCount(0);
  await page.getByRole("button", { name: "… 2 unchanged blocks" }).click();
  await expect(row("Steady two.")).toBeFocused();
  await expect(row("Steady three.")).toBeVisible();

  // A changed diagram draws the old one on request.
  const flow = page.locator("[data-diff-row]").filter({ has: page.getByRole("img", { name: "Diagram" }) });
  await expect(flow.getByRole("img", { name: "Diagram" })).toHaveCount(1);
  await flow.getByRole("button", { name: "Show v2's diagram" }).click();
  await expect(flow.getByRole("img", { name: "Diagram" })).toHaveCount(2);
  await expect(flow.getByRole("button", { name: "Hide v2's diagram" })).toHaveAttribute("aria-expanded", "true");

  // Comments are offered on an added block and not on a removed one.
  await expect(added.getByRole("button", { name: "Comment on this block" })).toHaveCount(1);
  await expect(removed.getByRole("button", { name: "Comment on this block" })).toHaveCount(0);

  if (isPhone(page)) {
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
  }

  // Comparing with another version, and Back.
  await page.getByLabel("Compare with").selectOption({ label: "since v1" });
  await expect(page).toHaveURL(/\?from=1$/);
  await expect(page.getByText("since v1 · Title changed")).toBeVisible();
  await page.goBack();
  await expect(page).toHaveURL(/\?from=2$/);

  // Another version keeps the view on, and v1 turns it off.
  const version = page.getByLabel("Version", { exact: true });
  await version.selectOption({ label: "v2 of 3" });
  await expect(page).toHaveURL(/\?v=2&from=1$/);
  await expect(page.getByLabel("Compare with")).toHaveValue("1");
  await version.selectOption({ label: "v1 of 3" });
  await expect(page).toHaveURL(/\?v=1$/);
  await expect(page.getByRole("switch", { name: "Show changes" })).toHaveCount(0);

  // Turning it off drops `from`.
  await page.goto(`${address}?from=2`);
  const toggle = page.getByRole("switch", { name: "Show changes" });
  await expect(toggle).toBeChecked();
  await label.click();
  await expect(page).toHaveURL(new RegExp(`${address}$`));
  await expect(page.getByLabel("Compare with")).toHaveCount(0);

  // A `from` that isn't older than the version shown is not found.
  await page.goto(`${address}?v=2&from=2`);
  await expect(page.getByRole("heading", { name: "This document isn't here" })).toBeVisible();
});

test("a paragraph that moves shows as removed where it was and added where it is, beside a fold", async ({
  page,
  heapPath,
}) => {
  const created = await page.request.post(`/api/v1${heapPath}/items`, {
    headers,
    data: { title: "Move a paragraph", need: "expected" },
  });
  const { key } = (await created.json()) as { key: string };
  const documents = `/api/v1${heapPath}/items/${key}/documents`;
  const moved = "The paragraph that moves to the end.";
  const first = await page.request.post(documents, {
    headers,
    data: { title: "Moves", source: [moved, ...STEADY, "Steady five.", ""].join("\n\n") },
  });
  expect(first.status()).toBe(201);
  const second = await page.request.post(`${documents}/1/versions`, {
    headers,
    data: { title: "Moves", source: [...STEADY, "Steady five.", moved, ""].join("\n\n") },
  });
  expect(second.status()).toBe(201);

  await page.goto(`${heapPath}/items/${key}/d1?from=1`);
  const rows = page.locator("[data-diff-row]").filter({ hasText: moved });
  await expect(rows).toHaveCount(2);
  await expect(rows.first().getByText("removed", { exact: true })).toHaveCount(1);
  await expect(rows.last().getByText("added", { exact: true })).toHaveCount(1);

  // Unfolding the run between them keeps both rows.
  await expect(page.locator("[data-diff-row]").filter({ hasText: "Steady three." })).toHaveCount(0);
  await page.getByRole("button", { name: /^… \d+ unchanged blocks$/ }).click();
  await expect(page.locator("[data-diff-row]").filter({ hasText: "Steady three." })).toBeVisible();
  await expect(rows).toHaveCount(2);
});
