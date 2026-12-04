// The Data page (ux.md, Data): what a team's heaps did over 7, 30 or 90 days, as charts. Server build only.
import { expect, isPhone, test } from "./fixtures";

const headers = { "x-csrf-protection": "1" };

test("on a phone a tap on a bar puts its numbers under the chart's title, labels first", async ({ page, heapPath }) => {
  test.skip(!isPhone(page), "Only a phone has the line under the title; wider screens hover.");
  const created = await page.request.post(`/api/v1${heapPath}/items`, {
    headers,
    data: { title: "Rotate the certs", need: "expected" },
  });
  expect(created.status()).toBe(201);
  const { key, version } = (await created.json()) as { key: string; version: number };
  const closed = await page.request.patch(`/api/v1${heapPath}/items/${key}`, {
    headers: { ...headers, "If-Match": `"${version}"` },
    data: { state: "done" },
  });
  expect(closed.status()).toBe(200);

  const team = /^\/teams\/([^/]+)\//.exec(heapPath)?.[1];
  await page.goto(`/teams/${team}/data?days=7`);
  const chart = page.getByRole("region", { name: "Items closed" });
  await expect(chart.getByText("Tap a bar for its numbers.")).toBeVisible();

  // Today is the last of seven bars, right of the 40px y axis.
  const plot = chart.locator("svg.recharts-surface").first();
  // The third chart is below the fold on a phone, and the mouse only reaches what is on screen.
  await plot.scrollIntoViewIfNeeded();
  const box = await plot.boundingBox();
  const [width, height] = [box?.width ?? 0, box?.height ?? 0];
  const [x, y] = [(box?.x ?? 0) + 40 + ((width - 44) * 13) / 14, (box?.y ?? 0) + height * 0.5];
  // A finger's tap reaches the page as a pointer move, then a click, so the chart knows which bar is under it.
  await page.mouse.move(x, y);
  await page.mouse.click(x, y);
  // The labels as the legend writes them, zeros included.
  await expect(chart.getByText(/^\d{1,2} \w{3} · so far: Done 1, Won't do 0, Became 0$/)).toBeVisible();
});
