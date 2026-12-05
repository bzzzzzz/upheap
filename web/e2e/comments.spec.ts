// Comments on an item (ux.md, The item §18): the thread under the context, and the field that adds to it. Added here
// as a person would, through the item's own field. Server build only.
import { expect, fillEditor, isPhone, itemPane, openItem, test } from "./fixtures";

const headers = { "x-csrf-protection": "1" };

test("a comment is added from the item's field and reads under Comments with its author", async ({
  page,
  heapPath,
}) => {
  const created = await page.request.post(`/api/v1${heapPath}/items`, {
    headers,
    data: { title: "Rotate the certs", need: "expected" },
  });
  expect(created.status()).toBe(201);
  await page.goto(heapPath);
  await openItem(page, "Rotate the certs");

  const pane = itemPane(page);
  const comments = pane.getByRole("region", { name: "Comments", exact: true });
  // Without comments the heading is just "Comments", and the field is there to add the first.
  await expect(comments.getByRole("heading", { name: "Comments", exact: true })).toBeVisible();
  const field = comments.getByLabel("Add a comment");
  const send = comments.getByRole("button", { name: "Comment", exact: true });
  await expect(send).toBeDisabled();
  await fillEditor(field, "   ");
  await expect(send).toBeDisabled();
  await fillEditor(field, "Use the internal CA\nfor staging.");
  await expect(send).toBeEnabled();
  // Rounded: layout can land a 44 px control a hair short, such as 43.99997.
  if (isPhone(page)) {
    expect(Math.round((await send.boundingBox())?.height ?? 0)).toBeGreaterThanOrEqual(44);
    expect(Math.round((await send.boundingBox())?.width ?? 0)).toBeGreaterThan(200);
  }
  await send.click();

  // What only the server's answer shows: the count, the author, the text with its line break, the cleared field.
  await expect(comments.getByRole("heading", { name: "Comments 1", exact: true })).toBeVisible();
  const first = comments.getByRole("listitem");
  await expect(first).toHaveCount(1);
  await expect(first).toContainText("Tester ·");
  await expect(first).toContainText("Use the internal CA");
  await expect(first).toContainText("for staging.");
  await expect(first.locator("br")).toHaveCount(1);
  // Empty: the placeholder is all the field holds.
  await expect(field).toHaveText("Add a comment");
  await expect(field).toBeFocused();
  await expect(comments.getByRole("status")).toHaveText("Comment added");

  // A second one follows the first, and the item's own fields are untouched.
  await fillEditor(field, "Installed it in staging.");
  await send.click();
  await expect(comments.getByRole("heading", { name: "Comments 2", exact: true })).toBeVisible();
  await expect(comments.getByRole("listitem").last()).toContainText("Installed it in staging.");
  await expect(pane.getByLabel("Title", { exact: true })).toHaveValue("Rotate the certs");

  // A reload shows them from the server, in order.
  await page.reload();
  const reloaded = itemPane(page).getByRole("region", { name: "Comments", exact: true });
  await expect(reloaded.getByRole("listitem")).toHaveCount(2);
  await expect(reloaded.getByRole("listitem").first()).toContainText("Use the internal CA");
});

test("a comment renders as Markdown and never runs raw HTML", async ({ page, heapPath }) => {
  const created = await page.request.post(`/api/v1${heapPath}/items`, {
    headers,
    data: { title: "Rotate the certs", need: "expected" },
  });
  expect(created.status()).toBe(201);
  const { key } = await created.json();
  const added = await page.request.post(`/api/v1${heapPath}/items/${key}/comments`, {
    headers,
    data: { body: "Do **both**:\n\n- staging\n- prod\n\nthen tell <b>us</b>\nsoon" },
  });
  expect(added.ok()).toBe(true);
  await page.goto(`${heapPath}/items/${key}`);
  const comment = itemPane(page).getByRole("region", { name: "Comments", exact: true }).locator("ul > li").first();
  await expect(comment.locator("strong")).toHaveText("both");
  await expect(comment.getByRole("listitem")).toHaveText(["staging", "prod"]);
  await expect(comment.locator("br")).toHaveCount(1);
  await expect(comment.locator("b")).toHaveCount(0);
  await expect(comment).not.toContainText("<b>");
});

test("an item fetch that read the item before a comment doesn't take the comment away", async ({ page, heapPath }) => {
  const created = await page.request.post(`/api/v1${heapPath}/items`, {
    headers,
    data: { title: "Rotate the certs", need: "expected" },
  });
  expect(created.status()).toBe(201);
  const { key } = await created.json();
  await page.goto(`${heapPath}/items/${key}`);
  const comments = itemPane(page).getByRole("region", { name: "Comments", exact: true });
  const field = comments.getByLabel("Add a comment");
  const send = comments.getByRole("button", { name: "Comment", exact: true });
  // The item has loaded, so the fetch held below is the one the refusal starts.
  await expect(field).toBeVisible();

  // A refused comment fetches the item again. That fetch reads the item, with no comment yet, and is held until the
  // next comment has landed, so its answer arrives after the saved one, as it can on a slow machine.
  const itemPath = new RegExp(`/api/v1/teams/[^/]+/heaps/[^/]+/items/${key}$`);
  let release = () => {};
  const released = new Promise<void>((resolve) => (release = resolve));
  let read = () => {};
  const isRead = new Promise<void>((resolve) => (read = resolve));
  let held = false;
  await page.route(itemPath, async (route) => {
    if (held || route.request().method() !== "GET") return route.fallback();
    held = true;
    const stale = await route.fetch();
    read();
    await released;
    await route.fulfill({ response: stale, headers: { ...stale.headers(), "x-held": "1" } });
  });
  const commentsPath = new RegExp(`/api/v1/teams/[^/]+/heaps/[^/]+/items/${key}/comments$`);
  await page.route(commentsPath, (route) =>
    route.fulfill({
      status: 500,
      contentType: "application/problem+json",
      body: JSON.stringify({ status: 500, code: "internal", title: "Something went wrong on the server" }),
    }),
  );
  await fillEditor(field, "Use the internal CA.");
  await send.click();
  await expect(comments.getByRole("alert")).toBeVisible();
  await isRead;
  await page.unroute(commentsPath);

  await send.click();
  await expect(comments.getByRole("heading", { name: "Comments 1", exact: true })).toBeVisible();
  // The held answer, read before the comment, doesn't take it away. The comment's write fetches the item again too,
  // so the held answer is told apart by its header. The page reads it and runs a task after it before the check, so a
  // stale write would be on screen by then.
  const staleIn = page.waitForResponse((response) => response.headers()["x-held"] === "1");
  release();
  await (await staleIn).finished();
  await page.evaluate(() => new Promise((resolve) => setTimeout(resolve)));
  await expect(comments.getByRole("heading", { name: "Comments 1", exact: true })).toBeVisible();
  await expect(comments.getByRole("listitem")).toHaveCount(1);
  await page.unroute(itemPath);
});
