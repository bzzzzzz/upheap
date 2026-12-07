// The web app behind a sign-on proxy (ux.md, Sign in and create account): the server signs people in from the ID token
// the proxy forwards, so a browser here is signed in by a header on every request, as the proxy does it.
import { expect, type Browser, type BrowserContext } from "@playwright/test";

import { watchCsp } from "./csp";
import { HEAP_URL, uniqueUser } from "./fixtures";
import { PROXY_HEADER, SIGNED_OUT_PAGE, test, type ProxyServer } from "./proxyServer";

/** A browser context of its own on the proxy server, signed in as nobody until a test gives it a token. */
async function newContext(browser: Browser, proxyServer: ProxyServer, cspViolations: string[]) {
  const context = await browser.newContext({ baseURL: proxyServer.baseURL, timezoneId: "UTC" });
  watchCsp(context, cspViolations);
  return context;
}

/** Signs `context` in as a person the issuer names: the proxy puts their token in the header of every request. */
async function signInAs(context: BrowserContext, proxyServer: ProxyServer, person: { subject: string; email: string }) {
  const token = proxyServer.idToken({ sub: person.subject, email: person.email, name: "Pia Proxy" });
  await context.setExtraHTTPHeaders({ [PROXY_HEADER]: token });
}

function newPerson() {
  const { email, username } = uniqueUser();
  return { subject: `sub-${username}`, email, username };
}

test("a new person picks a username on the first visit and is signed in by the header after", async ({
  browser,
  proxyServer,
  cspViolations,
}) => {
  const person = newPerson();
  const context = await newContext(browser, proxyServer, cspViolations);
  const page = await context.newPage();
  await signInAs(context, proxyServer, person);

  await page.goto("/");
  await expect(page).toHaveURL(/\/login\/provider$/);
  await expect(page.getByRole("heading", { name: "Pick a username" })).toBeVisible();
  await expect(page.getByText("Pia Proxy")).toBeVisible();
  await expect(page.getByText(person.email)).toBeVisible();
  await page.getByLabel("Username").fill(person.username);
  await page.getByRole("button", { name: "Create account" }).click();

  await expect(page).toHaveURL(new RegExp(`/teams/${person.username}/heaps/personal$`));
  await expect(page.getByRole("heading", { name: "Personal" })).toBeVisible();

  await page.reload();
  await expect(page).toHaveURL(HEAP_URL);
  await expect(page.getByRole("heading", { name: "Personal" })).toBeVisible();
  await context.close();
});

test("without the header the sign-in page says so and offers only Try again", async ({
  browser,
  proxyServer,
  cspViolations,
}) => {
  const context = await newContext(browser, proxyServer, cspViolations);
  const page = await context.newPage();

  await page.goto("/");
  await expect(page).toHaveURL(/\/login$/);
  await expect(
    page.getByText(
      "This server signs you in through your organisation's single sign-on, which didn't sign you in. Try again, or ask whoever runs this server.",
    ),
  ).toBeVisible();
  await expect(page.getByRole("link", { name: "Try again" })).toBeVisible();
  await expect(page.getByLabel("Password")).toHaveCount(0);
  await expect(page.getByRole("link", { name: /Sign in with/ })).toHaveCount(0);
  await expect(page.getByRole("tab", { name: "Create account" })).toHaveCount(0);
  await context.close();
});

test("Try again goes back to the page once the header is there", async ({ browser, proxyServer, cspViolations }) => {
  const person = newPerson();
  const context = await newContext(browser, proxyServer, cspViolations);
  const page = await context.newPage();
  await signInAs(context, proxyServer, person);
  await page.goto("/");
  await page.getByLabel("Username").fill(person.username);
  await page.getByRole("button", { name: "Create account" }).click();
  await expect(page).toHaveURL(HEAP_URL);

  await context.setExtraHTTPHeaders({});
  await page.goto("/login?redirect=/teams");
  await expect(page.getByRole("link", { name: "Try again" })).toBeVisible();
  await signInAs(context, proxyServer, person);
  // A page load, which is what sends a real proxy through its sign-in, not a move inside the app.
  const loaded = page.waitForRequest((request) => request.isNavigationRequest() && request.url().endsWith("/teams"));
  await page.getByRole("link", { name: "Try again" }).click();
  await loaded;

  await expect(page).toHaveURL(/\/teams$/);
  await expect(page.getByRole("heading", { name: "Teams" })).toBeVisible();
  await context.close();
});

test("Sign out goes to the proxy's sign-out page", async ({ browser, proxyServer, cspViolations }) => {
  const person = newPerson();
  const context = await newContext(browser, proxyServer, cspViolations);
  const page = await context.newPage();
  await signInAs(context, proxyServer, person);
  await page.goto("/");
  await page.getByLabel("Username").fill(person.username);
  await page.getByRole("button", { name: "Create account" }).click();
  await expect(page).toHaveURL(HEAP_URL);

  await page.goto("/account");
  await page.getByRole("main").getByRole("button", { name: "Sign out", exact: true }).click();

  await expect(page).toHaveURL(/\/realm\/logout$/);
  await expect(page.getByText(SIGNED_OUT_PAGE)).toBeVisible();
  await context.close();
});
