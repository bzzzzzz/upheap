// An item's documents: listed in the item pane, read on their own page, a version at a time, and commented on. Published
// through the API as the CLI does. Server build only.
import { expect, fillEditor, isPhone, itemPane, openItem, test } from "./fixtures";

const headers = { "x-csrf-protection": "1" };

const FIRST = "# The first plan\n\nOnly a paragraph.\n";
const SECOND = [
  "# The second plan",
  "",
  "## Steps",
  "",
  "| Where | Who |",
  "| --- | --- |",
  "| staging | Ada |",
  "",
  "```sh",
  "make rotate",
  "```",
  "",
].join("\n");

test("a document is listed on its item, read on its page and switched between versions", async ({ page, heapPath }) => {
  const created = await page.request.post(`/api/v1${heapPath}/items`, {
    headers,
    data: { title: "Rotate the certs", need: "expected" },
  });
  expect(created.status()).toBe(201);
  const { key } = (await created.json()) as { key: string };
  const documents = `/api/v1${heapPath}/items/${key}/documents`;
  const first = await page.request.post(documents, { headers, data: { title: "The first plan", source: FIRST } });
  expect(first.status()).toBe(201);
  const second = await page.request.post(`${documents}/1/versions`, {
    headers,
    data: { title: "The second plan", source: SECOND },
  });
  expect(second.status()).toBe(201);

  // The item lists it with its latest title and version, and the link opens its page.
  await page.goto(heapPath);
  await openItem(page, "Rotate the certs");
  const section = itemPane(page).getByRole("region", { name: "Documents", exact: true });
  await expect(section.getByRole("link", { name: "The second plan" })).toBeVisible();
  await expect(section).toContainText(`${key}.d1 · v2`);
  await section.getByRole("link", { name: "The second plan" }).click();

  await expect(page).toHaveURL(new RegExp(`${heapPath}/items/${key}/d1$`));
  await expect(page.getByRole("heading", { level: 1, name: "The second plan" })).toBeVisible();
  await expect(page.getByRole("heading", { level: 2, name: "The second plan" })).toBeVisible();
  await expect(page.getByRole("heading", { level: 3, name: "Steps" })).toBeVisible();
  await expect(page.getByRole("cell", { name: "staging" })).toBeVisible();
  await expect(page.locator("pre code")).toHaveText("make rotate\n");
  await expect(page.locator("[data-block-key]").first()).toBeVisible();
  const version = page.getByLabel("Version", { exact: true });
  await expect(version.locator("option:checked")).toHaveText("v2 of 2");
  await expect(page.getByText("Tester ·")).toBeVisible();

  // An earlier version, as a step of the history.
  await version.selectOption({ label: "v1 of 2" });
  await expect(page).toHaveURL(/\?v=1$/);
  await expect(page.getByRole("heading", { level: 1, name: "The first plan" })).toBeVisible();
  await expect(version.locator("option:checked")).toHaveText("v1 of 2");
  await page.goBack();
  await expect(page.getByRole("heading", { level: 1, name: "The second plan" })).toBeVisible();
  await page.goForward();
  await expect(page.getByRole("heading", { level: 1, name: "The first plan" })).toBeVisible();
  await version.selectOption({ label: "v2 of 2" });
  await expect(page).toHaveURL(new RegExp(`/items/${key}/d1$`));
  await expect(page.getByRole("heading", { level: 1, name: "The second plan" })).toBeVisible();

  // Nothing is wider than the screen.
  if (isPhone(page)) {
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
  }

  // The item opens over its list again.
  await page.getByRole("link", { name: "Open the item" }).click();
  await expect(page).toHaveURL(new RegExp(`${heapPath}/items/${key}$`));
  await expect(itemPane(page).getByLabel("Title", { exact: true })).toHaveValue("Rotate the certs");

  // The short link opens the same page, and a version that isn't there is not found.
  const [, team, heap] = /\/teams\/([^/]+)\/heaps\/([^/]+)$/.exec(heapPath) ?? [];
  await page.goto(`/h/${team}/${heap}/${key}/d1?v=1`);
  await expect(page).toHaveURL(new RegExp(`${heapPath}/items/${key}/d1\\?v=1$`));
  await expect(page.getByRole("heading", { level: 1, name: "The first plan" })).toBeVisible();
  await page.goto(`${heapPath}/items/${key}/d1?v=9`);
  await expect(page.getByRole("heading", { name: "This document isn't here" })).toBeVisible();
  await page.goto(`${heapPath}/items/${key}/x1`);
  await expect(page.getByRole("heading", { name: "Page not found" })).toBeVisible();
});

test("comments on a document show beside their block, among the other versions' or inline, and are added and replied to", async ({
  page,
  heapPath,
}) => {
  const created = await page.request.post(`/api/v1${heapPath}/items`, {
    headers,
    data: { title: "Rotate the certs", need: "expected" },
  });
  expect(created.status()).toBe(201);
  const { key } = (await created.json()) as { key: string };
  const documents = `/api/v1${heapPath}/items/${key}/documents`;
  const first = await page.request.post(documents, {
    headers,
    data: { title: "The plan", source: "Block A.\n\nBlock B.\n" },
  });
  expect(first.status()).toBe(201);
  const [keyA, keyB] = ((await first.json()) as { blocks: { key: string }[] }).blocks.map((block) => block.key);
  const second = await page.request.post(`${documents}/1/versions`, {
    headers,
    data: { title: "The plan", source: "Block A.\n\nBlock B, edited.\n" },
  });
  expect(second.status()).toBe(201);
  const keyEdited = ((await second.json()) as { blocks: { key: string }[] }).blocks[1]?.key;
  for (const [block, body] of [
    [keyA, "About block A."],
    [keyB, "About the old B."],
  ]) {
    const commented = await page.request.post(`${documents}/1/comments`, {
      headers,
      data: { body, version: 1, block },
    });
    expect(commented.status()).toBe(201);
  }

  // The page at v2: the kept block has its count, and the other comment is among the other versions', with v1's text.
  const wide = (page.viewportSize()?.width ?? 0) >= 1280;
  await page.goto(`${heapPath}/items/${key}/d1`);
  const count = page.getByRole("button", { name: "1 comment on this block", exact: true });
  await expect(count).toHaveCount(1);
  const comments = page.getByRole("region", { name: "Comments", exact: true });
  const rail = wide ? page.getByRole("complementary", { name: "Comments" }) : comments;
  await expect(rail.getByRole("heading", { name: "Comments 2", exact: true })).toBeVisible();
  const others = rail.getByRole("region", { name: "On other versions", exact: true });
  await expect(others).toContainText("v1");
  await expect(others).toContainText("Block B.");
  await expect(others).toContainText("About the old B.");
  const onA = page.locator("li[id^='thread-']").filter({ hasText: "About block A." });
  if (wide) {
    await expect(onA).toBeVisible();
    await count.click();
    await expect(onA).toBeFocused();
  } else {
    // Narrow: the threads are under their block, behind its count.
    await expect(onA).toHaveCount(0);
    await count.click();
    await expect(onA).toBeVisible();
    await expect(count).toHaveAttribute("aria-expanded", "true");
  }
  await expect(onA).toContainText("· v1");

  // A comment on the edited block through its +, then a reply to it.
  const plus = page.locator(`[id="open-block:${keyEdited}"]`);
  await page.locator(`[data-block-key="${keyEdited}"]`).hover();
  await plus.click();
  const form = page.getByRole("textbox", { name: "Comment on this block", exact: true });
  await fillEditor(form, "Why edited?");
  await page.getByRole("button", { name: "Comment", exact: true }).click();
  const added = page.locator("li[id^='thread-']").filter({ hasText: "Why edited?" });
  await expect(added).toBeVisible();
  await expect(added).toBeFocused();
  await expect(page.getByRole("status").filter({ hasText: "Comment added" })).toHaveCount(1);
  await expect(form).toHaveCount(0);

  await added.getByRole("button", { name: "Reply", exact: true }).click();
  await fillEditor(page.getByRole("textbox", { name: "Reply", exact: true }), "Typo fixed.");
  await added.locator("form").getByRole("button", { name: "Reply", exact: true }).click();
  await expect(added).toContainText("Typo fixed.");
  await expect(added.locator("form")).toHaveCount(0);
  await expect(added.getByRole("button", { name: "Reply", exact: true })).toBeFocused();
  await expect(rail.getByRole("heading", { name: "Comments 4", exact: true })).toBeVisible();

  // A comment on the whole document, and nothing wider than the screen.
  await rail.getByRole("button", { name: "Comment on the document", exact: true }).click();
  await fillEditor(page.getByRole("textbox", { name: "Comment on the document", exact: true }), "Overall: good.");
  await page.getByRole("button", { name: "Comment", exact: true }).click();
  await expect(rail.getByRole("region", { name: "On the document", exact: true })).toContainText("Overall: good.");
  if (isPhone(page)) {
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
  }

  // The item's Documents row counts them all.
  await page.goto(heapPath);
  await openItem(page, "Rotate the certs");
  await expect(itemPane(page).getByRole("region", { name: "Documents", exact: true })).toContainText(
    `${key}.d1 · v2 · 5 comments`,
  );
});

// A 1×1 PNG.
const PNG = Buffer.from(
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==",
  "base64",
);

test("a document draws its Mermaid diagrams and shows its own images, and nothing in a diagram runs", async ({
  page,
  heapPath,
}) => {
  const created = await page.request.post(`/api/v1${heapPath}/items`, {
    headers,
    data: { title: "Draw the flow", need: "expected" },
  });
  const { key } = (await created.json()) as { key: string };
  const upload = await page.request.post(`/api/v1${heapPath}/items/${key}/images`, {
    headers: { ...headers, "content-type": "application/octet-stream" },
    data: PNG,
  });
  expect(upload.status()).toBe(201);
  const { address } = (await upload.json()) as { address: string };
  const source = [
    "# The flow",
    "",
    "```mermaid",
    "flowchart LR",
    "  A[Start] --> B[End]",
    "```",
    "",
    `![The mockup](${address})`,
    "",
    "```mermaid",
    "flowchart LR",
    '  C["<img src=x onerror=\\"window.__pwned=1\\">"] --> D["<script>window.__pwned=1</script>"]',
    "  click C call pwn()",
    "```",
    "",
  ].join("\n");
  const published = await page.request.post(`/api/v1${heapPath}/items/${key}/documents`, {
    headers,
    data: { title: "The flow", source },
  });
  expect(published.status()).toBe(201);

  await page.addInitScript(() => {
    (window as unknown as { pwn: () => void }).pwn = () => {
      (window as unknown as { __pwned: number }).__pwned = 1;
    };
  });
  await page.goto(`${heapPath}/items/${key}/d1`);
  const diagrams = page.getByRole("img", { name: "Diagram" });
  await expect(diagrams.first()).toBeVisible();
  await expect
    .poll(() => diagrams.first().evaluate((img) => (img as HTMLImageElement).naturalWidth))
    .toBeGreaterThan(0);
  const mockup = page.getByRole("img", { name: "The mockup" });
  await expect.poll(() => mockup.evaluate((img) => (img as HTMLImageElement).naturalWidth)).toBeGreaterThan(0);
  // The hostile diagram is drawn, or shows as its code if it can't be.
  await expect(
    page.getByRole("img", { name: "Diagram" }).nth(1).or(page.getByText("click C call pwn()")),
  ).toBeVisible();
  await page.waitForTimeout(300);
  expect(await page.evaluate(() => (window as unknown as { __pwned?: number }).__pwned)).toBeUndefined();
});

test("a document draws its charts, with their numbers on hover or tap and in a table", async ({ page, heapPath }) => {
  const created = await page.request.post(`/api/v1${heapPath}/items`, {
    headers,
    data: { title: "Show the numbers", need: "expected" },
  });
  const { key } = (await created.json()) as { key: string };
  const bar = {
    type: "bar",
    title: "Runs per week",
    x: "week",
    series: [
      { field: "reached", label: "Reached", unit: "runs" },
      { field: "failed", label: "Failed", unit: "runs" },
    ],
    data: [
      { week: "Oct 6", reached: 12, failed: 2 },
      { week: "Oct 13", reached: 18, failed: 1 },
    ],
  };
  const pie = {
    type: "pie",
    title: "Who ran them",
    x: "who",
    series: [{ field: "runs", label: "Runs" }],
    data: [
      { who: "Agents", runs: 42 },
      { who: "People", runs: 27 },
    ],
  };
  const source = ["```chart", JSON.stringify(bar), "```", "", "```chart", JSON.stringify(pie), "```", ""].join("\n");
  const published = await page.request.post(`/api/v1${heapPath}/items/${key}/documents`, {
    headers,
    data: { title: "The numbers", source },
  });
  expect(published.status()).toBe(201);

  await page.goto(`${heapPath}/items/${key}/d1`);
  const chart = page.getByRole("region", { name: "Runs per week" });
  await expect(chart).toBeVisible();
  await expect(page.getByRole("region", { name: "Who ran them" })).toBeVisible();
  await expect(page.getByText("Agents 42 · 61%")).toBeVisible();
  if (isPhone(page)) {
    await expect(chart.getByText("Tap a bar for its numbers.")).toBeVisible();
    const plot = chart.locator("svg.recharts-surface").first();
    const box = await plot.boundingBox();
    // A finger's tap reaches the page as a pointer move, then a click, so the chart knows which bar is under it.
    const [x, y] = [(box?.x ?? 0) + (box?.width ?? 0) * 0.85, (box?.y ?? 0) + (box?.height ?? 0) * 0.5];
    await page.mouse.move(x, y);
    await page.mouse.click(x, y);
    // Labels first and as the author wrote them, as in the tooltip.
    await expect(chart.getByText("Oct 13: Reached 18 runs, Failed 1 runs", { exact: true })).toBeVisible();
  } else {
    const plot = chart.locator("svg.recharts-surface").first();
    const box = await plot.boundingBox();
    await page.mouse.move((box?.x ?? 0) + (box?.width ?? 0) * 0.85, (box?.y ?? 0) + (box?.height ?? 0) * 0.5);
    await expect(chart.getByText("Reached: 18 runs")).toBeVisible();
  }

  const show = chart.getByRole("button", { name: "Show data" });
  await show.click();
  await expect(chart.getByRole("button", { name: "Hide data" })).toHaveAttribute("aria-expanded", "true");
  await expect(chart.getByRole("cell", { name: "18", exact: true })).toBeVisible();
  await expect
    .poll(() => chart.evaluate((section) => Math.round(section.getBoundingClientRect().right)))
    .toBeLessThanOrEqual(page.viewportSize()?.width ?? 0);
  await expect
    .poll(() => page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth))
    .toBeLessThanOrEqual(0);
});
