// The base of every test: a test fails if the server's Content-Security-Policy blocked anything on its pages.
import { expect, test as base, type BrowserContext, type Page } from "@playwright/test";

/**
 * Collects into `violations` the console errors about the server's Content-Security-Policy that the pages of `context`
 * log, those open now and those opened later. `test` does it for the test's own context; a test that makes another
 * calls this on it with the same list.
 */
export function watchCsp(context: BrowserContext, violations: string[]) {
  const collect = (page: Page) =>
    page.on("console", (message) => {
      if (message.type() === "error" && message.text().includes("Content Security Policy")) {
        violations.push(message.text());
      }
    });
  context.pages().forEach(collect);
  context.on("page", collect);
}

export const test = base.extend<{ cspViolations: string[] }>({
  /**
   * The console errors about the server's Content-Security-Policy that the test's pages log. The policy is part of the
   * app, so a test fails if it blocked anything, unless the test provoked it and cleared the list.
   */
  cspViolations: [
    async ({ context }, use) => {
      const violations: string[] = [];
      watchCsp(context, violations);
      await use(violations);
      expect(violations).toEqual([]);
    },
    { auto: true },
  ],
});

export { expect };
