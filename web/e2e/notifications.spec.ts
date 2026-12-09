// The bell (ux.md, Notifications): the golden path of being added to a team by an admin.
import { watchCsp } from "./csp";
import { expect, PASSWORD, test, uniqueUser } from "./fixtures";

const CSRF = { "x-csrf-protection": "1" };

test("being added to a team shows under the bell until it is marked seen", async ({
  page,
  browser,
  cspViolations,
}, testInfo) => {
  // The page is signed in as the admin. A second person has a context of their own.
  const created = await page.request.post("/api/v1/teams", {
    headers: CSRF,
    data: { name: "Acme", slug: `t-${crypto.randomUUID().slice(0, 8)}` },
  });
  expect(created.status()).toBe(201);
  const { slug } = (await created.json()) as { slug: string };
  const context = await browser.newContext(testInfo.project.use);
  watchCsp(context, cspViolations);
  try {
    const registered = await context.request.post("/api/v1/auth/register", {
      headers: CSRF,
      data: { ...uniqueUser(), display_name: "Sam Ortiz", password: PASSWORD },
    });
    expect(registered.status()).toBe(201);
    const { id } = (await registered.json()) as { id: string };
    const added = await page.request.post(`/api/v1/teams/${slug}/members`, { headers: CSRF, data: { user_id: id } });
    expect(added.status()).toBe(201);

    const sam = await context.newPage();
    await sam.goto("./");
    await sam.getByRole("button", { name: "Notifications, 1 new" }).click();
    const list = sam.getByRole("dialog", { name: "Notifications" });
    await expect(list.getByText("Tester added you to Acme")).toBeVisible();

    const seen = sam.waitForResponse(
      (response) => response.request().method() === "POST" && response.url().includes("/acknowledge"),
    );
    await list.getByRole("button", { name: "Seen", exact: true }).click();
    await seen;

    await expect(sam.getByRole("button", { name: "Notifications", exact: true })).toBeVisible();
    await expect(list.getByText("Tester added you to Acme")).toBeVisible();
    await expect(list.getByRole("button", { name: "Seen", exact: true })).toHaveCount(0);
  } finally {
    await context.close();
  }
});
