// An item's documents: listed in the item pane, read on their own page, a version at a time, and commented on. Published
// through the API as the CLI does. Server build only.
import { createSocket } from "node:dgram";

import type { Page } from "@playwright/test";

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
  // Mermaid is the frame's: the app's own page never asks for it, and the frame page is fetched once.
  const requests: { url: string; fromApp: boolean }[] = [];
  page.on("request", (request) => requests.push({ url: request.url(), fromApp: request.frame() === page.mainFrame() }));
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
  expect(requests.filter(({ fromApp, url }) => fromApp && /mermaid/i.test(url))).toEqual([]);
  expect(requests.filter(({ url }) => url.endsWith("/mermaid-frame.html"))).toHaveLength(1);
  // The frame goes with the page's diagrams, so it never sees another document's.
  const renderer = page.locator('iframe[src$="mermaid-frame.html"]');
  await expect(renderer).toHaveCount(1);
  await page.getByRole("link", { name: "Open the item" }).click();
  await expect(page).toHaveURL(new RegExp(`${heapPath}/items/${key}$`));
  await expect(renderer).toHaveCount(0);
});

test("a Mermaid diagram can't make its readers fetch an outside address", async ({
  page,
  heapPath,
  baseURL,
  cspViolations,
}) => {
  const created = await page.request.post(`/api/v1${heapPath}/items`, {
    headers,
    data: { title: "Track the readers", need: "expected" },
  });
  const { key } = (await created.json()) as { key: string };
  // Each way a diagram could load an address, with an address of its own. Mermaid draws one diagram at a time, in
  // order, so the image shape goes last: once the policy has blocked it, the others have been drawn.
  const source = [
    "```mermaid",
    '%%{init: {"htmlLabels": true, "flowchart": {"htmlLabels": true}}}%%',
    "flowchart LR",
    "  A[\"<img src='https://labels.invalid/t'>\"] --> B[End]",
    "```",
    "",
    "```mermaid",
    "---",
    "config:",
    "  htmlLabels: true",
    "---",
    "flowchart LR",
    "  C[\"<img src='https://frontmatter.invalid/t'>\"] --> D[End]",
    "```",
    "",
    "```mermaid",
    '%%{init: {"themeCSS": ".node rect { fill: url(https://css.invalid/t); } svg { background: url(https://css.invalid/b); }"}}%%',
    "flowchart LR",
    "  E[Start] --> F[End]",
    "```",
    "",
    "```mermaid",
    "flowchart LR",
    '  G@{ img: "https://shape.invalid/t", label: "Shape" } --> H[End]',
    "```",
    "",
  ].join("\n");
  const published = await page.request.post(`/api/v1${heapPath}/items/${key}/documents`, {
    headers,
    data: { title: "Track the readers", source },
  });
  expect(published.status()).toBe(201);

  // Every request for another origin, but those the policy blocked before they were sent: with the policy as it is,
  // this only fails if the policy is loosened.
  const outside = new Set<string>();
  page.on("request", (request) => {
    const url = request.url();
    if (/^https?:/.test(url) && !url.startsWith(baseURL ?? "")) outside.add(url);
  });
  page.on("requestfailed", (request) => {
    if (request.failure()?.errorText === "csp") outside.delete(request.url());
  });
  await page.goto(`${heapPath}/items/${key}/d1`);
  // Only the image shape tries, and the policy of the frame Mermaid draws in stops it: the settings that let the others try are ignored.
  // Blocked, its image may fail the drawing, and then the block stays as its code.
  await expect.poll(() => cspViolations.length).toBeGreaterThan(0);
  await expect(page.getByRole("img", { name: "Diagram" }).nth(2)).toBeVisible();
  expect(cspViolations).toEqual([expect.stringContaining("'https://shape.invalid/t'")]);
  cspViolations.length = 0;
  await expect.poll(() => [...outside]).toEqual([]);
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

/** Publishes a document of `source` on a new item and answers its key and the addresses of each of its blocks. */
async function publishBlocks(page: Page, heapPath: string, title: string, source: string) {
  const created = await page.request.post(`/api/v1${heapPath}/items`, { headers, data: { title, need: "expected" } });
  const { key } = (await created.json()) as { key: string };
  const published = await page.request.post(`/api/v1${heapPath}/items/${key}/documents`, {
    headers,
    data: { title, source },
  });
  expect(published.status()).toBe(201);
  const { blocks } = (await published.json()) as { blocks: { key: string }[] };
  const addresses = blocks.map((block) => `/api/v1${heapPath}/items/${key}/documents/1/versions/1/blocks/${block.key}`);
  // The web app's page showing each block alone, full width.
  const pages = blocks.map((block) => `${heapPath}/items/${key}/d1/versions/1/blocks/${block.key}`);
  return { key, addresses, pages };
}

test("a document shows an html block live in a frame, sized to its content", async ({ page, heapPath }) => {
  const source = [
    "```html",
    '<title>Filter bar</title><div style="height:300px;background:#fde68a">Filters</div>',
    "```",
    "",
    "```html",
    '<div style="height:3000px">Tall</div>',
    "```",
    "",
  ].join("\n");
  const { key, pages } = await publishBlocks(page, heapPath, "The mockup", source);
  await page.emulateMedia({ colorScheme: "dark" });

  await page.goto(`${heapPath}/items/${key}/d1`);

  const frame = page.locator('iframe[title="Filter bar"]');
  await expect(page.getByText("HTML by Tester, not Upheap. Upheap never asks for your password here.")).toHaveCount(2);
  const line = page.getByText("HTML by Tester, not Upheap.").first();
  await expect(line).toBeVisible();
  // Above the frame, outside it.
  const lineBox = await line.boundingBox();
  const frameBox = await frame.boundingBox();
  expect((lineBox?.y ?? 0) + (lineBox?.height ?? 0)).toBeLessThanOrEqual(frameBox?.y ?? -1);
  await expect(page.frameLocator('iframe[title="Filter bar"]').getByText("Filters")).toBeVisible();
  await expect.poll(async () => Math.round((await frame.boundingBox())?.height ?? 0)).toBeGreaterThanOrEqual(300);
  expect(Math.round((await frame.boundingBox())?.height ?? 0)).toBeLessThan(400);
  // A panel of its own colour in dark mode too.
  await expect(frame).toHaveCSS("background-color", "rgb(255, 255, 255)");
  const links = page.getByRole("link", { name: "Open full width ↗" });
  await expect(links.first()).toHaveAttribute("href", pages[0] ?? "");
  await expect(links.first()).toHaveAttribute("target", "_blank");
  await expect(page.getByText("Scrolls inside")).toHaveCount(1);

  const tall = page.locator('iframe[title="HTML block"]');
  const cap = await page.evaluate(() => Math.min(Math.round(0.8 * window.innerHeight), 1600));
  await expect.poll(async () => Math.round((await tall.boundingBox())?.height ?? 0)).toBe(cap);
  await expect(page.getByText("Scrolls inside")).toBeVisible();
  await expect(links.nth(1)).toHaveAttribute("href", pages[1] ?? "");
  if (isPhone(page)) {
    expect(Math.round((await links.first().boundingBox())?.height ?? 0)).toBeGreaterThanOrEqual(44);
  }
});

test("an html block is sized to where its content ends, not to the window", async ({ page, heapPath }) => {
  const source = [
    "```html",
    '<title>Full page</title><style>body{min-height:100vh}</style><div style="height:120px">Short</div>',
    "```",
    "",
    "```html",
    '<title>Modal</title><div style="height:200px">Page</div>',
    '<div style="position:fixed;inset:0;background:#0006">Dialog</div>',
    "```",
    "",
    "```html",
    '<title>Dropdown</title><div style="position:relative"><button>Menu</button>',
    '<div style="position:absolute;top:40px;height:300px">Options</div></div>',
    "```",
    "",
    "```html",
    '<title>Chart</title><svg width="100" height="200"></svg>',
    "```",
    "",
    "```html",
    "<title>Menu</title><style>#p{display:none;position:absolute;top:40px;height:300px}#m:checked+#p{display:block}</style>",
    '<input type="checkbox" id="m" aria-label="Open"><div id="p">Shown</div>',
    "```",
    "",
  ].join("\n");
  const { key } = await publishBlocks(page, heapPath, "The page", source);

  await page.goto(`${heapPath}/items/${key}/d1`);

  // A frame off screen may not lay out, so it reports nothing until it is scrolled to.
  const height = async (title: string) => {
    const frame = page.locator(`iframe[title="${title}"]`);
    await frame.scrollIntoViewIfNeeded();
    return Math.round((await frame.boundingBox())?.height ?? 0);
  };
  await expect(page.frameLocator('iframe[title="Full page"]').getByText("Short")).toBeVisible();
  // Each is its content and the body's default 8px margins: the fixed overlay doesn't count, the panel hanging
  // below its parent does.
  await expect.poll(() => height("Full page")).toBe(136);
  await expect.poll(() => height("Modal")).toBe(216);
  await expect.poll(() => height("Dropdown")).toBe(356);
  // An inline svg sits on the baseline: the line box below it counts too.
  await expect.poll(() => height("Chart")).toBeGreaterThanOrEqual(220);
  expect(await height("Chart")).toBeLessThan(240);
  await expect(page.getByText("Scrolls inside")).toHaveCount(0);

  // A panel that only CSS shows grows the frame when it appears.
  await expect.poll(() => height("Menu")).toBeLessThan(100);
  await page.frameLocator('iframe[title="Menu"]').getByRole("checkbox", { name: "Open" }).check();
  await expect.poll(() => height("Menu")).toBeGreaterThanOrEqual(348);
});

test("the sandbox of an html block holds without scripts", async ({
  page,
  heapPath,
  context,
  cspViolations,
}, testInfo) => {
  test.skip(testInfo.project.name !== "desktop", "The sandbox doesn't depend on the width.");
  const probe = async () => {
    const out: string[] = [];
    const note = (name: string, blocked: boolean) => out.push(name + ":" + (blocked ? "blocked" : "LEAK"));
    const attempt = (name: string, fn: () => void) => {
      try {
        fn();
        note(name, false);
      } catch {
        note(name, true);
      }
    };
    attempt("cookie", () => {
      if (!document.cookie) throw new Error("none");
    });
    attempt("storage", () => {
      localStorage.getItem("a");
      sessionStorage.getItem("a");
    });
    attempt("parent", () => window.parent.document);
    const rejects = (promise: Promise<unknown>) =>
      promise.then(
        () => false,
        () => true,
      );
    note("fetch-api", await rejects(fetch("/api/v1/me")));
    note("fetch-net", await rejects(fetch("http://evil.test/x")));
    new Image().src = "http://evil.test/img";
    note("popup", window.open("http://evil.test/pop") === null);
    try {
      if (window.top) window.top.location.href = "http://evil.test/top";
      out.push("top:LEAK");
    } catch {
      out.push("top:blocked");
    }
    const form = document.createElement("form");
    form.action = "http://evil.test/form";
    form.method = "post";
    document.body.append(form);
    form.submit();
    return out;
  };
  const source = ["```html", "<p>Probe</p>", "```", ""].join("\n");
  const { key } = await publishBlocks(page, heapPath, "The probe", source);
  let requests = 0;
  await page.route("http://evil.test/**", (route) => {
    requests += 1;
    return route.abort();
  });
  let pages = 0;
  context.on("page", () => {
    pages += 1;
  });

  await page.goto(`${heapPath}/items/${key}/d1`);
  const url = page.url();

  await expect(page.frameLocator('iframe[title="HTML block"]').getByText("Probe")).toBeVisible();
  // The block's scripts don't run, so the probes run from here, in the frame, whatever its policy says.
  const inner = page.frames().find((frame) => frame.url().includes("/blocks/"));
  const results = await inner?.evaluate(probe);
  expect(results).toEqual([
    "cookie:blocked",
    "storage:blocked",
    "parent:blocked",
    "fetch-api:blocked",
    "fetch-net:blocked",
    "popup:blocked",
    "top:blocked",
  ]);
  expect(page.url()).toBe(url);
  // The frame can't navigate itself to another site: the page's frame-src stops it before any request, and Chromium
  // shows an error page in the frame. Navigating is done from here, after the results are read, so they are not lost.
  await inner?.evaluate(() => {
    location.href = "http://evil.test/nav";
  });
  await expect.poll(() => inner?.url()).toBe("chrome-error://chromewebdata/");
  expect(requests).toBe(0);
  expect(pages).toBe(0);
  // The frame's own policy and the page's frame-src logged what the probes tried: that is the test, not a fault.
  expect(cspViolations).not.toHaveLength(0);
  cspViolations.length = 0;
});

test("an html block is served only to a frame, and shows full width in a sandboxed frame of its own page", async ({
  page,
  heapPath,
  context,
  cspViolations,
}, testInfo) => {
  test.skip(testInfo.project.name !== "desktop", "The sandbox doesn't depend on the width.");
  const source = ["```html", "<p>Own page</p>", "```", ""].join("\n");
  const { key, addresses, pages } = await publishBlocks(page, heapPath, "The own page", source);
  let requests = 0;
  await page.route("http://evil.test/**", (route) => {
    requests += 1;
    return route.abort();
  });
  let opened = 0;
  context.on("page", () => {
    opened += 1;
  });

  // Opened as a tab's page, the block could navigate the tab anywhere, so its address answers frames only.
  const direct = await page.goto(addresses[0] ?? "");
  expect(direct?.status()).toBe(404);

  await page.goto(pages[0] ?? "");

  const frame = page.locator('iframe[title="HTML block"]');
  await expect(frame).toHaveAttribute("sandbox", "allow-scripts");
  await expect(page.frameLocator('iframe[title="HTML block"]').getByText("Own page")).toBeVisible();
  await expect(page.getByText("HTML by Tester, not Upheap. Upheap never asks for your password here.")).toBeVisible();
  await expect(page.getByRole("link", { name: "← Back to the document" })).toHaveAttribute(
    "href",
    `${heapPath}/items/${key}/d1?v=1`,
  );
  const viewport = page.viewportSize();
  await expect.poll(async () => Math.round((await frame.boundingBox())?.width ?? 0)).toBe(viewport?.width ?? -1);
  const box = await frame.boundingBox();
  expect(Math.round((box?.y ?? 0) + (box?.height ?? 0))).toBe(viewport?.height ?? -1);
  const url = page.url();
  const inner = page
    .frames()
    .find((candidate) => candidate.url().includes("/blocks/") && candidate !== page.mainFrame());
  expect(await inner?.evaluate(() => origin)).toBe("null");
  // Neither the frame nor the tab around it goes anywhere.
  await inner?.evaluate(() => {
    try {
      if (window.top) window.top.location.href = "http://evil.test/top";
    } catch {
      // Refused by the sandbox.
    }
    location.href = "http://evil.test/nav";
  });
  await expect.poll(() => inner?.url()).toBe("chrome-error://chromewebdata/");
  expect(page.url()).toBe(url);
  expect(requests).toBe(0);
  expect(opened).toBe(0);
  // The page's frame-src logged the frame's navigation: that is the test, not a fault.
  expect(cspViolations).not.toHaveLength(0);
  cspViolations.length = 0;
});

test("an html block that opens a WebRTC connection sends nothing", async ({
  page,
  heapPath,
  cspViolations,
}, testInfo) => {
  test.skip(testInfo.project.name !== "desktop", "What a block may run doesn't depend on the width.");
  const stun = createSocket("udp4");
  let messages = 0;
  stun.on("message", () => {
    messages += 1;
  });
  await new Promise<void>((resolve) => stun.bind(0, "127.0.0.1", resolve));
  const script = `
document.getElementById("r").textContent = "ran";
const connection = new RTCPeerConnection({ iceServers: [{ urls: "stun:127.0.0.1:${stun.address().port}" }] });
connection.createDataChannel("x");
connection.createOffer().then((offer) => connection.setLocalDescription(offer));`;
  // Inline handlers and javascript: URLs are refused too.
  const handlers = [
    `<img src="data:," onerror="document.getElementById('r').textContent='ran'">`,
    `<svg onload="document.getElementById('r').textContent='ran'"></svg>`,
    `<iframe src="javascript:parent.document.getElementById('r').textContent='ran'"></iframe>`,
  ];
  const source = ["```html", '<pre id="r">static</pre>', ...handlers, `<script>${script}</script>`, "```", ""].join(
    "\n",
  );
  const { key } = await publishBlocks(page, heapPath, "The beacon", source);

  await page.goto(`${heapPath}/items/${key}/d1`);

  // Chromium logs a CSP error when it refuses the script: that is the sign it was refused, not just slow.
  await expect.poll(() => cspViolations.length).toBeGreaterThan(0);
  await expect(page.frameLocator('iframe[title="HTML block"]').locator("#r")).toHaveText("static");
  expect(messages).toBe(0);
  stun.close();
  cspViolations.length = 0;
});
