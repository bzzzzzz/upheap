// The Teams and Team pages (ux.md, Teams and Team): making a team, sharing it, and managing its heaps
// and members.
import type { APIRequestContext, Browser, Page, TestInfo } from "@playwright/test";

import { watchCsp } from "./csp";
import { addItem, createTeam, expect, expectFitsWidth, isPhone, PASSWORD, test, uniqueUser } from "./fixtures";

/** Registers someone else, in a request context of their own so the page stays signed in as itself. */
async function registerOther(request: APIRequestContext, display_name: string) {
  const user = uniqueUser();
  const registered = await request.post("/api/v1/auth/register", {
    headers: { "x-csrf-protection": "1" },
    data: { ...user, display_name, password: PASSWORD },
  });
  expect(registered.status()).toBe(201);
  return user;
}

/** The member search, by its exact name: the hint describes it without being part of it. */
const memberSearch = (page: Page) =>
  page.getByRole("combobox", { name: "Add a member by username, name or email", exact: true });

/** Adds the user `username` from the member search: with Enter on a wider screen, a tap on the result on a phone. */
async function addMember(page: Page, username: string) {
  const search = memberSearch(page);
  await search.fill(username);
  if (isPhone(page)) {
    await page.getByRole("option", { name: new RegExp(`@${username}`) }).click();
  } else {
    await expect(page.getByRole("option", { selected: true })).toContainText(`@${username}`);
    await search.press("Enter");
  }
  await expect(search).toHaveValue("");
}

const members = (page: Page) => page.getByRole("region", { name: /^Members/ });
const heaps = (page: Page) => page.getByRole("region", { name: "Heaps" });

test("a team is created with or without a link name, and a taken one is said under its field", async ({ page }) => {
  const linkName = `t-${crypto.randomUUID().slice(0, 8)}`;

  // Without a link name the server makes one from the name, and the note doesn't guess it.
  await page.goto("/teams");
  await page.getByRole("button", { name: "+ Create team" }).click();
  const form = page.getByRole("form", { name: "Create a team" });
  await expect(form.getByText("You'll be its admin.", { exact: true })).toBeVisible();
  await page.getByLabel("Name", { exact: true }).fill("Garden Club");
  await page.getByRole("button", { name: "Create", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Garden Club", level: 1 })).toBeVisible();
  await expect(page).toHaveURL(/\/teams\/garden-club(-\d+)?$/);
  await expect(page.getByText("Teams · you're an admin")).toBeVisible();

  // With one, the note shows the link.
  await page.goto("/teams");
  await page.getByRole("button", { name: "+ Create team" }).click();
  await page.getByLabel("Name", { exact: true }).fill("Acme");
  await page.getByLabel("Link name").fill(linkName);
  await expect(form.getByText(`/teams/${linkName} · you'll be its admin`)).toBeVisible();
  await page.getByRole("button", { name: "Create", exact: true }).click();
  await expect(page).toHaveURL(new RegExp(`/teams/${linkName}$`));

  // The same link name again is taken: the error is under Link name, which gets focus, and typing clears it.
  await page.goto("/teams");
  await page.getByRole("button", { name: "+ Create team" }).click();
  await page.getByLabel("Name", { exact: true }).fill("Acme again");
  const link = page.getByLabel("Link name");
  await link.fill(linkName);
  await page.getByRole("button", { name: "Create", exact: true }).click();
  await expect(link).toHaveAttribute("aria-invalid", "true");
  await expect(link).toHaveAccessibleDescription("That's taken. Pick another.");
  await expect(link).toBeFocused();
  await link.press("End");
  await link.pressSequentially("-2");
  await expect(link).not.toHaveAttribute("aria-invalid");

  // Escape closes the form, and focus goes back to Create team.
  await link.press("Escape");
  await expect(form).toHaveCount(0);
  await expect(page.getByRole("button", { name: "+ Create team" })).toBeFocused();

  // The rows say the role, members and heaps.
  const acme = page.getByRole("listitem").filter({ has: page.getByRole("link", { name: "Open Acme" }) });
  await expect(acme).toContainText("Admin · 1 member · 1 heap");
  const personal = page.getByRole("listitem").filter({ hasText: "Only you" });
  await expect(personal).toContainText("Only you · 1 heap");
});

test("a heap is added with or without a link name, and a taken one is said under its field", async ({ page }) => {
  await createTeam(page, "Gardeners");
  const teamPath = new URL(page.url()).pathname;
  const form = page.getByRole("form", { name: "New heap" });

  // Without a link name the server makes one from the name, and no link shows.
  await page.getByRole("button", { name: "+ New heap" }).click();
  await page.getByLabel("New heap name").fill("Seed Swap");
  await expect(form.getByText("New link:")).toHaveCount(0);
  await page.getByRole("button", { name: "Add heap" }).click();
  await expect(heaps(page).getByRole("link", { name: /Seed Swap/ })).toHaveAttribute(
    "href",
    `${teamPath}/heaps/seed-swap`,
  );

  // With one, the form shows the new link, and the heap gets it.
  await page.getByRole("button", { name: "+ New heap" }).click();
  await page.getByLabel("New heap name").fill("Compost");
  await page.getByLabel("Link name").fill("rot");
  await expect(form.getByText(`${teamPath}/heaps/rot`)).toBeVisible();
  await page.getByRole("button", { name: "Add heap" }).click();
  await expect(heaps(page).getByRole("link", { name: /Compost/ })).toHaveAttribute("href", `${teamPath}/heaps/rot`);

  // The same link name again is taken: the error is under Link name, which gets focus, and typing clears it.
  await page.getByRole("button", { name: "+ New heap" }).click();
  await page.getByLabel("New heap name").fill("Compost again");
  const link = page.getByLabel("Link name");
  await link.fill("rot");
  await page.getByRole("button", { name: "Add heap" }).click();
  await expect(link).toHaveAttribute("aria-invalid", "true");
  await expect(link).toHaveAccessibleDescription("That's taken. Pick another.");
  await expect(link).toBeFocused();
  await link.press("End");
  await link.pressSequentially("-2");
  await expect(link).not.toHaveAttribute("aria-invalid");
});

test("the counts come from the server: open items per heap, members per team", async ({ page, request }) => {
  const grace = await registerOther(request, "Grace Hopper");
  await createTeam(page, "Counting");
  await page.getByRole("button", { name: "+ New heap" }).click();
  await page.getByLabel("New heap name").fill("Ledger");
  await page.getByRole("button", { name: "Add heap" }).click();
  await expect(heaps(page).getByText("0 open")).toBeVisible();

  // Two items in the new heap; the team's page counts them.
  const teamPath = new URL(page.url()).pathname;
  await heaps(page)
    .getByRole("link", { name: /Ledger/ })
    .click();
  await addItem(page, "Balance the books");
  await addItem(page, "File the receipts");
  await page.goto(teamPath);
  await expect(heaps(page).getByText("2 open")).toBeVisible();

  await addMember(page, grace.username);
  await expect(page.getByRole("heading", { name: "Members · 2" })).toBeVisible();
  await page.goto("/teams");
  const row = page.getByRole("listitem").filter({ has: page.getByRole("link", { name: "Open Counting" }) });
  await expect(row).toContainText("Admin · 2 members · 2 heaps");
});

test("a member is added from the search with the keyboard, and removing one says what happens", async ({
  page,
  request,
}) => {
  const sam = await registerOther(request, "Sam Ortiz");
  await createTeam(page, "Acme");
  await page.getByRole("button", { name: "+ New heap" }).click();
  await page.getByLabel("New heap name").fill("Launch");
  await page.getByRole("button", { name: "Add heap" }).click();
  await expect(heaps(page).getByText("Launch", { exact: true })).toBeVisible();

  // On a wider screen the arrows and Enter pick from the results. On a phone nothing is highlighted and the keyboard's
  // Enter adds no one: a tap does. Someone already in the team can't be added.
  const search = memberSearch(page);
  await expect(search).toHaveAccessibleName("Add a member by username, name or email");
  await expect(search).toHaveAccessibleDescription("They need an account first");
  await search.fill(sam.username);
  const option = page.getByRole("option", { name: new RegExp(`Sam Ortiz @${sam.username}`) });
  if (isPhone(page)) {
    await expect(option).toBeVisible();
    await expect(option).toHaveAttribute("aria-selected", "false");
    await expect(option).not.toContainText("Add as member");
    await search.press("Enter");
    await expect(search).toHaveValue(sam.username);
    await expect(page.getByRole("heading", { name: "Members · 1" })).toBeVisible();
    await option.click();
  } else {
    await expect(option).toHaveAttribute("aria-selected", "true");
    await expect(option).toContainText("Add as member");
    await search.press("ArrowDown");
    await search.press("Enter");
  }
  await expect(search).toHaveValue("");
  await expect(page.getByRole("heading", { name: "Members · 2" })).toBeVisible();
  await search.fill(sam.username);
  await expect(option).toContainText("Already a member");
  await expect(option).toHaveAttribute("aria-disabled", "true");
  await search.fill("zzzzzz-nobody");
  await expect(page.getByText("No one matches.")).toBeVisible();
  await search.fill("");

  // Sam was added by an admin and hasn't acted yet: the row says so, and why, in text that touch, keyboard and screen
  // readers reach too. The member who made the team isn't marked.
  const why = "Added by an admin. Hasn't acted in the team yet.";
  if (isPhone(page)) {
    await expect(members(page).getByRole("listitem").filter({ hasText: "Sam Ortiz" })).toContainText("Member · added");
    await members(page).getByRole("button", { name: "Actions for Sam Ortiz" }).click();
    const sheet = page.getByRole("dialog", { name: "Sam Ortiz" });
    await expect(sheet.getByText(why)).toBeVisible();
    await expect(sheet).toHaveAccessibleDescription(why);
    await page.keyboard.press("Escape");
    await expect(sheet).toHaveCount(0);
  } else {
    const samRow = members(page).getByRole("listitem").filter({ hasText: "Sam Ortiz" });
    await expect(samRow.getByText(why)).toBeVisible();
    await expect(samRow.getByText("Added", { exact: true })).toHaveAccessibleDescription(why);
  }
  await expect(members(page).getByText(why)).toHaveCount(isPhone(page) ? 0 : 1);

  const question =
    "Remove Sam Ortiz from Acme? They lose access to Acme and Launch. Their items stay. Acme's invite links stop working.";
  if (isPhone(page)) {
    // On a phone the row's actions are in a sheet, which asks there.
    await members(page).getByRole("button", { name: "Actions for Sam Ortiz" }).click();
    const sheet = page.getByRole("dialog", { name: "Sam Ortiz" });
    await expect(sheet.getByText(`Sam Ortiz · @${sam.username} · Member`)).toBeVisible();
    await sheet.getByRole("button", { name: "Make admin" }).click();
    await expect(sheet).toHaveCount(0);
    await expect(members(page).getByRole("listitem").filter({ hasText: "Sam Ortiz" })).toContainText("Admin");
    await members(page).getByRole("button", { name: "Actions for Sam Ortiz" }).click();
    const removeRow = page
      .getByRole("dialog", { name: "Sam Ortiz" })
      .getByRole("button", { name: "Remove from Acme…" });
    await removeRow.click();
    const confirm = page.getByRole("alertdialog", { name: "Sam Ortiz" });
    await expect(confirm).toHaveAccessibleDescription(question);
    // Cancel goes back to the row that asked.
    await confirm.getByRole("button", { name: "Cancel" }).click();
    await expect(removeRow).toBeFocused();
    await removeRow.click();
    await confirm.getByRole("button", { name: "Remove", exact: true }).click();
  } else {
    const samRow = members(page).getByRole("listitem").filter({ hasText: "Sam Ortiz" });
    await samRow.getByRole("button", { name: "Make admin" }).click();
    await expect(samRow.getByRole("button", { name: "Make member" })).toBeVisible();
    const remove = samRow.getByRole("button", { name: "Remove" });
    await remove.click();
    const confirm = page.getByRole("alertdialog", { name: question });
    await expect(confirm).toBeFocused();
    // Escape puts focus back on Remove.
    await page.keyboard.press("Escape");
    await expect(confirm).toHaveCount(0);
    await expect(remove).toBeFocused();
    await remove.click();
    await page.getByRole("alertdialog", { name: question }).getByRole("button", { name: "Cancel" }).click();
    await expect(remove).toBeFocused();
    await remove.click();
    await page.getByRole("alertdialog", { name: question }).getByRole("button", { name: "Remove" }).click();
  }
  await expect(page.getByRole("heading", { name: "Members · 1" })).toBeVisible();
  await expect(members(page).getByText("Sam Ortiz")).toHaveCount(0);
});

test("a heap's ⋯ renames it, archives and unarchives it, and shows its history", async ({ page, heapPath }) => {
  // The team's page, in either build: there the user is the team's admin.
  await page.goto(heapPath.replace(/\/heaps\/[^/]+$/, ""));
  await page.getByRole("button", { name: "+ New heap" }).click();
  await page.getByLabel("New heap name").fill("Garden");
  await page.getByRole("button", { name: "Add heap" }).click();

  const choose = async (heap: string, action: string) => {
    await heaps(page)
      .getByRole("button", { name: `Actions for ${heap}` })
      .click();
    // A menu: a popover on a wider screen, a sheet from the bottom on a phone.
    await page.getByRole("menuitem", { name: action, exact: true }).click();
  };

  await choose("Garden", "Rename");
  const name = page.getByLabel("Name of heap Garden");
  await expect(name).toBeFocused();
  await name.fill("Allotment");
  await name.press("Enter");
  await expect(heaps(page).getByText("Allotment", { exact: true })).toBeVisible();
  // Focus goes back to the ⋯ the editor came from, after Save and after Escape.
  await expect(heaps(page).getByRole("button", { name: "Actions for Allotment" })).toBeFocused();
  await choose("Allotment", "Link name");
  const link = page.getByLabel("Link name of heap Allotment");
  await expect(link).toBeFocused();
  await link.press("Escape");
  await expect(link).toHaveCount(0);
  await expect(heaps(page).getByRole("button", { name: "Actions for Allotment" })).toBeFocused();

  // Archiving offers Undo in the toast.
  await choose("Allotment", "Archive");
  await expect(heaps(page).getByText("Archived", { exact: true })).toBeVisible();
  const toast = page.getByRole("status").filter({ hasText: "“Allotment” is archived." });
  await expect(toast).toBeVisible();
  await toast.getByRole("button", { name: "Undo" }).click();
  await expect(heaps(page).getByText("Archived", { exact: true })).toHaveCount(0);
  await choose("Allotment", "Archive");
  await expect(heaps(page).getByText("Archived", { exact: true })).toBeVisible();
  await choose("Allotment", "Unarchive");
  await expect(heaps(page).getByText("Archived", { exact: true })).toHaveCount(0);

  await choose("Allotment", "History");
  // The rename, with the name before it struck through.
  await expect(heaps(page).getByRole("deletion").filter({ hasText: "Garden" })).toBeVisible();
});

test("the team's ⋯ renames it, changes its link name and opens its activity", async ({ page }) => {
  const linkName = `t-${crypto.randomUUID().slice(0, 8)}`;
  await createTeam(page, "Orchard");
  const more = page.getByRole("button", { name: /^More for / });

  await more.click();
  await page.getByRole("menuitem", { name: "Rename" }).click();
  const name = page.getByLabel("Team name");
  await expect(name).toBeFocused();
  await name.fill("Orchard Co");
  await name.press("Enter");
  await expect(page.getByRole("heading", { name: "Orchard Co", level: 1 })).toBeVisible();
  await expect(more).toBeFocused();

  await more.click();
  await page.getByRole("menuitem", { name: "Link name" }).click();
  const link = page.getByLabel("Team link name");
  await expect(link).toBeFocused();
  // Escape leaves it as it was.
  await link.press("Escape");
  await expect(link).toHaveCount(0);
  await expect(more).toBeFocused();
  // So does Enter with nothing changed.
  await more.click();
  await page.getByRole("menuitem", { name: "Link name" }).click();
  await expect(link).toBeFocused();
  await link.press("Enter");
  await expect(link).toHaveCount(0);
  await expect(more).toBeFocused();
  await more.click();
  await page.getByRole("menuitem", { name: "Link name" }).click();
  await link.fill(linkName);
  await link.press("Enter");
  await expect(page).toHaveURL(new RegExp(`/teams/${linkName}$`));

  await more.click();
  await page.getByRole("menuitem", { name: "Activity" }).click();
  await expect(page).toHaveURL(new RegExp(`/teams/${linkName}/activity$`));
});

test("the team's activity fits the screen with a long team name", async ({ page }) => {
  const name = "Q".repeat(100);
  await createTeam(page, name);
  await page.getByRole("button", { name: /^More for / }).click();
  await page.getByRole("menuitem", { name: "Activity" }).click();
  await expect(page.getByRole("heading", { name: "Team activity", level: 1 })).toBeVisible();
  await expect(page.getByRole("main").getByText(name).first()).toBeVisible();
  await expectFitsWidth(page, "The team's activity");
});

test("leaving asks first, and the last admin is told why they can't", async ({ page, request }) => {
  const grace = await registerOther(request, "Grace Hopper");
  await createTeam(page, "Rota");
  await expect(page.getByText("You are the only admin, so you can't leave until someone else is one.")).toBeVisible();
  await addMember(page, grace.username);
  if (isPhone(page)) {
    await members(page).getByRole("button", { name: "Actions for Grace Hopper" }).click();
    await page.getByRole("dialog", { name: "Grace Hopper" }).getByRole("button", { name: "Make admin" }).click();
  } else {
    await members(page)
      .getByRole("listitem")
      .filter({ hasText: "Grace Hopper" })
      .getByRole("button", { name: "Make admin" })
      .click();
  }

  const leave = page.getByRole("button", { name: "Leave team" });
  await leave.click();
  await page.getByRole("group", { name: "Leave team" }).getByRole("button", { name: "Cancel" }).click();
  await expect(leave).toBeFocused();
  await leave.click();
  await expect(page.getByText("Leave Rota? You'll lose access to its heaps.")).toBeVisible();
  await page.getByRole("button", { name: "Leave", exact: true }).click();
  await expect(page).toHaveURL(/\/teams$/);
  await expect(page.getByRole("link", { name: "Open Rota" })).toHaveCount(0);
});

/** Makes Grace an admin of the team the page shows, from the member list. */
async function makeAdmin(page: Page, name: string) {
  if (isPhone(page)) {
    await members(page)
      .getByRole("button", { name: `Actions for ${name}` })
      .click();
    await page.getByRole("dialog", { name }).getByRole("button", { name: "Make admin" }).click();
  } else {
    await members(page)
      .getByRole("listitem")
      .filter({ hasText: name })
      .getByRole("button", { name: "Make admin" })
      .click();
  }
  await expect(members(page).getByRole("listitem").filter({ hasText: name })).toContainText("Admin");
}

const apiHeaders = { "x-csrf-protection": "1" };

test("leaving with the block keeps the team from adding you, until you lift it in Account", async ({
  page,
  request,
}) => {
  const grace = await registerOther(request, "Grace Hopper");
  await createTeam(page, "Rota");
  const slug = new URL(page.url()).pathname.split("/").pop();
  await addMember(page, grace.username);
  await makeAdmin(page, "Grace Hopper");

  const me = await (await page.request.get("/api/v1/me")).json();
  const found = await request.get(`/api/v1/users?query=${encodeURIComponent(me.user.username)}`);
  const userId = (await found.json()).users[0].id;
  const addMe = () => request.post(`/api/v1/teams/${slug}/members`, { headers: apiHeaders, data: { user_id: userId } });

  await page.getByRole("button", { name: "Leave team" }).click();
  const confirm = page.getByRole("group", { name: "Leave team" });
  const block = confirm.getByRole("checkbox", { name: "Don't let this team add me again" });
  await expect(block).not.toBeChecked();
  await expect(block).toHaveAccessibleDescription(/Its admins can't add you back/);
  await block.check();
  await confirm.getByRole("button", { name: "Leave", exact: true }).click();
  await expect(page).toHaveURL(/\/teams$/);

  await page.goto("/account");
  const card = page.getByRole("region", { name: "Teams you blocked" });
  await expect(card.getByRole("listitem").filter({ hasText: "Rota" })).toContainText("Blocked");
  const refused = await addMe();
  expect(refused.status()).toBe(409);
  expect((await refused.json()).code).toBe("user_not_addable");

  await card.getByRole("button", { name: "Unblock Rota" }).click();
  await expect(card.getByRole("status")).toHaveText("Unblocked Rota. Its admins can add you again.");
  await expect(card.getByRole("heading", { name: "Teams you blocked" })).toBeFocused();
  await expect(card.getByRole("listitem")).toHaveCount(0);
  expect((await addMe()).ok()).toBe(true);
});

test("an admin trying to add someone who blocked the team is told they can't be added", async ({ page, request }) => {
  const grace = await registerOther(request, "Grace Hopper");
  await createTeam(page, "Rota");
  const slug = new URL(page.url()).pathname.split("/").pop();
  await addMember(page, grace.username);
  const left = await request.post(`/api/v1/teams/${slug}/leave`, { headers: apiHeaders, data: { block_adds: true } });
  expect(left.ok()).toBe(true);
  // The page still lists her as a member.
  await page.reload();

  await memberSearch(page).fill(grace.username);
  if (isPhone(page)) {
    await page.getByRole("option", { name: new RegExp(`@${grace.username}`) }).click();
  } else {
    await expect(page.getByRole("option", { selected: true })).toContainText(`@${grace.username}`);
    await memberSearch(page).press("Enter");
  }
  await expect(page.getByText("This person can't be added to this team.")).toBeVisible();
});

test("giving up your own admin role asks first", async ({ page, request }) => {
  const sam = await registerOther(request, "Sam Ortiz");
  await createTeam(page, "Acme");
  await addMember(page, sam.username);
  const question =
    "Give up your admin role in Acme? You'll no longer manage its members and heaps, and only another admin can make you an admin again.";
  const myRow = members(page).getByRole("listitem").filter({ hasText: "(you)" });

  // Making someone else an admin acts at once.
  if (isPhone(page)) {
    await members(page).getByRole("button", { name: "Actions for Sam Ortiz" }).click();
    await page.getByRole("dialog", { name: "Sam Ortiz" }).getByRole("button", { name: "Make admin" }).click();
    await expect(members(page).getByRole("listitem").filter({ hasText: "Sam Ortiz" })).toContainText("Admin");

    await myRow.getByRole("button", { name: /^Actions for / }).click();
    const sheet = page.getByRole("dialog", { name: "Tester" });
    const makeMember = sheet.getByRole("button", { name: "Make member…" });
    await makeMember.click();
    const confirm = page.getByRole("alertdialog", { name: "Tester" });
    await expect(confirm).toHaveAccessibleDescription(question);
    // Cancel goes back to the row that asked.
    await confirm.getByRole("button", { name: "Cancel" }).click();
    await expect(makeMember).toBeFocused();
    await makeMember.click();
    await confirm.getByRole("button", { name: "Give up admin" }).click();
    await expect(page.getByRole("alertdialog")).toHaveCount(0);
    await expect(page.getByRole("dialog")).toHaveCount(0);
    await expect(myRow).toContainText("Member");
  } else {
    await members(page)
      .getByRole("listitem")
      .filter({ hasText: "Sam Ortiz" })
      .getByRole("button", { name: "Make admin" })
      .click();
    await expect(members(page).getByRole("listitem").filter({ hasText: "Sam Ortiz" })).toContainText("Admin");

    const makeMember = myRow.getByRole("button", { name: "Make member" });
    await makeMember.click();
    const confirm = page.getByRole("alertdialog", { name: question });
    await expect(confirm).toBeFocused();
    await expect(makeMember).toHaveAttribute("aria-expanded", "true");
    // Escape and Cancel put focus back on Make member.
    await page.keyboard.press("Escape");
    await expect(confirm).toHaveCount(0);
    await expect(makeMember).toBeFocused();
    await makeMember.click();
    await confirm.getByRole("button", { name: "Cancel" }).click();
    await expect(makeMember).toBeFocused();
    await makeMember.click();
    await confirm.getByRole("button", { name: "Give up admin" }).click();
    await expect(confirm).toHaveCount(0);
    await expect(myRow).toContainText("Member");
    await expect(myRow.getByRole("button", { name: /^Make (member|admin)$/ })).toHaveCount(0);
  }
});

test("Enter waits for the results of what was typed, not the ones still on screen", async ({ page, request }) => {
  test.skip(isPhone(page), "A phone's Enter never adds anyone; the member test covers that.");
  const sam = await registerOther(request, "Sam Ortiz");
  await createTeam(page, "Waiting");
  const search = memberSearch(page);
  await search.fill(sam.username);
  await expect(page.getByRole("option", { selected: true })).toContainText(`@${sam.username}`);

  // The next query's answer is held back, so Sam's results stay on screen for text that no longer names him.
  let release: () => void = () => undefined;
  const held = new Promise<void>((resolve) => (release = resolve));
  await page.route("**/api/v1/users?**", async (route) => {
    await held;
    await route.continue();
  });
  await search.fill(`${sam.username}-nobody`);
  await expect(page.getByRole("listbox", { name: "Matching users" })).toHaveAttribute("aria-busy", "true");
  await expect(page.getByRole("option", { selected: true })).toHaveCount(0);
  await search.press("Enter");
  release();
  await expect(page.getByText("No one matches.")).toBeVisible();
  await expect(page.getByRole("heading", { name: "Members · 1" })).toBeVisible();
  await expect(members(page).getByText("Sam Ortiz")).toHaveCount(0);
});

const inviteLinks = (page: Page) => page.getByRole("region", { name: "Invite links" });
const inviteLinkButton = (page: Page) => page.getByRole("button", { name: "Invite link", exact: true });
const REVOKE_QUESTION =
  /^Revoke your link that ends .+\? It stops working at once\. People who joined through it stay\.$/;

test("an admin makes, copies and revokes an invite link", async ({ page, context }) => {
  await context.grantPermissions(["clipboard-read", "clipboard-write"]);
  await createTeam(page, "Gate");
  const links = inviteLinks(page);
  await expect(links.getByRole("heading", { name: "Invite links" })).toBeVisible();
  await expect(links.getByText("Anyone with a link joins as a member.")).toBeVisible();
  await expect(links.getByRole("listitem")).toHaveCount(0);

  // The new link comes first, marked New, with focus on its Copy.
  await inviteLinkButton(page).click();
  const link = links.getByRole("listitem");
  await expect(link).toHaveCount(1);
  await expect(link).toContainText("Made by you");
  await expect(link).toContainText("New");
  await expect(link).toContainText(/ends .+/i);
  const copy = link.getByRole("button", { name: "Copy", exact: true });
  await expect(copy).toBeFocused();

  await copy.click();
  await expect(links.getByRole("status")).toHaveText("Link copied.");
  const copied = await page.evaluate(() => navigator.clipboard.readText());
  expect(copied).toMatch(new RegExp(`^${new URL(page.url()).origin}/invite/[A-Za-z0-9_-]{43}$`));

  // Revoke asks first; Cancel goes back to Revoke.
  if (isPhone(page)) {
    await link.getByRole("button", { name: /^Actions for the link / }).click();
    const sheet = page.getByRole("dialog", { name: "Invite link" });
    const revokeRow = sheet.getByRole("button", { name: "Revoke link…" });
    await revokeRow.click();
    const confirm = page.getByRole("alertdialog", { name: "Invite link" });
    await expect(confirm).toHaveAccessibleDescription(REVOKE_QUESTION);
    await confirm.getByRole("button", { name: "Cancel" }).click();
    await expect(revokeRow).toBeFocused();
    await revokeRow.click();
    await confirm.getByRole("button", { name: "Revoke", exact: true }).click();
    await expect(page.getByRole("dialog")).toHaveCount(0);
  } else {
    const revoke = link.getByRole("button", { name: "Revoke", exact: true });
    await revoke.click();
    const confirm = page.getByRole("alertdialog", { name: REVOKE_QUESTION });
    await expect(confirm).toBeFocused();
    await confirm.getByRole("button", { name: "Cancel" }).click();
    await expect(revoke).toBeFocused();
    await revoke.click();
    await page.keyboard.press("Escape");
    await expect(revoke).toBeFocused();
    await revoke.click();
    await confirm.getByRole("button", { name: "Revoke", exact: true }).click();
  }
  await expect(links.getByRole("listitem")).toHaveCount(0);
  await expect(links.getByRole("heading", { name: "Invite links" })).toBeFocused();

  // The team's Activity words both.
  await page.goto(`${new URL(page.url()).pathname}/activity`);
  await expect(page.getByText("You made an invite link")).toBeVisible();
  await expect(page.getByText("You revoked Tester's invite link")).toBeVisible();
});

test("a member sees no invite links, and Activity says who joined through one", async ({
  page,
  browser,
  cspViolations,
}, testInfo) => {
  await createTeam(page, "Door");
  const teamPath = new URL(page.url()).pathname;
  await inviteLinkButton(page).click();
  await expect(inviteLinks(page).getByRole("listitem")).toHaveCount(1);

  // Someone else joins through the link, in a context of their own.
  const other = await browser.newContext(testInfo.project.use);
  watchCsp(other, cspViolations);
  try {
    const user = uniqueUser();
    const registered = await other.request.post("/api/v1/auth/register", {
      headers: { "x-csrf-protection": "1" },
      data: { ...user, display_name: "Sam Ortiz", password: PASSWORD },
    });
    expect(registered.status()).toBe(201);
    const listed = await page.request.get(`/api/v1${teamPath}/invite-links`);
    const token = ((await listed.json()) as { links: { token: string }[] }).links[0]?.token;
    expect(token).toBeTruthy();
    const joined = await other.request.post(`/api/v1/invites/${token}/join`, { headers: { "x-csrf-protection": "1" } });
    expect(joined.status()).toBe(201);

    // A member sees the team, and none of the invite links.
    const theirs = await other.newPage();
    await theirs.goto(teamPath);
    await expect(theirs.getByRole("heading", { name: "Door", level: 1 })).toBeVisible();
    await expect(theirs.getByRole("heading", { name: /^Members/ })).toBeVisible();
    await expect(inviteLinkButton(theirs)).toHaveCount(0);
    await expect(theirs.getByRole("heading", { name: "Invite links" })).toHaveCount(0);
    await expect(theirs.getByText("Past links")).toHaveCount(0);
  } finally {
    await other.close();
  }

  await page.goto(`${teamPath}/activity`);
  await expect(page.getByText(/Sam Ortiz joined through Tester.s invite link/)).toBeVisible();
});

test("a copy the browser refuses shows the link to copy by hand", async ({ page }) => {
  test.skip(page.viewportSize()?.width !== 1280, "One width is enough for the fallback.");
  await page.addInitScript(() => {
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText: () => Promise.reject(new Error("denied")) },
      configurable: true,
    });
  });
  await createTeam(page, "Plain");
  await inviteLinkButton(page).click();
  const link = inviteLinks(page).getByRole("listitem");
  await link.getByRole("button", { name: "Copy", exact: true }).click();
  const field = link.getByRole("textbox", { name: "Invite link" });
  await expect(field).toHaveValue(new RegExp(`^${new URL(page.url()).origin}/invite/[A-Za-z0-9_-]{43}$`));
  await expect(field).toBeFocused();
  await expect(link.getByText("Copy it from here.")).toBeVisible();
  await expect(inviteLinks(page).getByRole("status")).toBeEmpty();
  await field.press("Escape");
  await expect(field).toHaveCount(0);
});

test("a phone copies an older link from its ⋯ sheet", async ({ page, context }) => {
  test.skip(!isPhone(page), "The sheet is the phone's.");
  await context.grantPermissions(["clipboard-read", "clipboard-write"]);
  await createTeam(page, "Older");
  const links = inviteLinks(page);
  await inviteLinkButton(page).click();
  await expect(links.getByRole("listitem")).toHaveCount(1);
  const listed = await page.request.get(`/api/v1${new URL(page.url()).pathname}/invite-links`);
  const first = ((await listed.json()) as { links: { token: string }[] }).links[0]?.token;
  await inviteLinkButton(page).click();
  await expect(links.getByRole("listitem")).toHaveCount(2);

  // The older link is the second row, and has no visible Copy.
  const older = links.getByRole("listitem").nth(1);
  await expect(older.getByRole("button", { name: "Copy", exact: true })).toHaveCount(0);
  await older.getByRole("button", { name: /^Actions for the link / }).click();
  await page.getByRole("dialog", { name: "Invite link" }).getByRole("button", { name: "Copy link" }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(links.getByRole("status")).toHaveText("Link copied.");
  const copied = await page.evaluate(() => navigator.clipboard.readText());
  expect(copied).toBe(`${new URL(page.url()).origin}/invite/${first}`);
});

/** Someone new joins the team of `page` through the working link with `token`, by the API, in a context of their own. */
async function joinThroughLink(browser: Browser, testInfo: TestInfo, token: string, name: string) {
  const other = await browser.newContext(testInfo.project.use);
  try {
    const registered = await other.request.post("/api/v1/auth/register", {
      headers: { "x-csrf-protection": "1" },
      data: { ...uniqueUser(), display_name: name, password: PASSWORD },
    });
    expect(registered.status()).toBe(201);
    const joined = await other.request.post(`/api/v1/invites/${token}/join`, { headers: { "x-csrf-protection": "1" } });
    expect(joined.status()).toBe(201);
  } finally {
    await other.close();
  }
}

/** The team's links as the API lists them, newest first. */
async function listLinks(page: Page) {
  const listed = await page.request.get(`/api/v1${new URL(page.url()).pathname}/invite-links`);
  return ((await listed.json()) as { links: { id: string; token: string | null }[] }).links;
}

test("an admin reads the history of a working link", async ({ page, browser }, testInfo) => {
  await createTeam(page, "Trail");
  await inviteLinkButton(page).click();
  const links = inviteLinks(page);
  await expect(links.getByRole("listitem")).toHaveCount(1);
  const [made] = await listLinks(page);
  await joinThroughLink(browser, testInfo, made?.token ?? "", "Sam Ortiz");

  const link = links.getByRole("listitem");
  if (isPhone(page)) {
    await link.getByRole("button", { name: /^Actions for the link / }).click();
    const sheet = page.getByRole("dialog", { name: "Invite link" });
    await sheet.getByRole("button", { name: "History", exact: true }).click();
    await expect(sheet.getByText("You made an invite link")).toBeVisible();
    await expect(sheet.getByText(/Sam Ortiz joined through Tester.s invite link/)).toBeVisible();
    await expect(sheet.getByRole("button", { name: "Hide history" })).toBeVisible();
  } else {
    const history = link.getByRole("button", { name: /^History of the link made by you that ends / });
    await expect(history).toHaveAttribute("aria-expanded", "false");
    await history.click();
    await expect(history).toHaveAttribute("aria-expanded", "true");
    await expect(history).toBeFocused();
    await expect(link.getByText("You made an invite link")).toBeVisible();
    await expect(link.getByText(/Sam Ortiz joined through Tester.s invite link/)).toBeVisible();
  }
});

test("past links list a revoked link, who joined and its history", async ({ page, browser }, testInfo) => {
  await createTeam(page, "Past");
  const links = inviteLinks(page);
  await inviteLinkButton(page).click();
  await expect(links.getByRole("listitem")).toHaveCount(1);
  await inviteLinkButton(page).click();
  await expect(links.getByRole("listitem")).toHaveCount(2);
  await expect(links.getByText(/Past links/)).toHaveCount(0);

  // Revoke the older link, after someone joins through it.
  const [, older] = await listLinks(page);
  await joinThroughLink(browser, testInfo, older?.token ?? "", "Sam Ortiz");
  const revoked = await page.request.post(`/api/v1${new URL(page.url()).pathname}/invite-links/${older?.id}/revoke`, {
    headers: { "x-csrf-protection": "1" },
  });
  expect(revoked.ok()).toBe(true);
  await page.reload();

  // Collapsed at first, with the working link alone in the list.
  const toggle = links.getByRole("button", { name: "Past links (1)" });
  await expect(toggle).toHaveAttribute("aria-expanded", "false");
  await expect(links.getByRole("listitem")).toHaveCount(1);
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-expanded", "true");
  await expect(toggle).toBeFocused();
  const past = links.getByRole("listitem").filter({ hasText: "revoked by you" });
  await expect(past).toHaveCount(1);
  if (isPhone(page)) {
    await expect(past).toContainText("Made by you · today");
    await expect(past).toContainText("Revoked by you today · 1 joined");
  } else {
    await expect(past).toContainText("Made by you today · revoked by you today · 1 joined");
  }

  // No Copy or Revoke on it; its History shows the revoke.
  await expect(past.getByRole("button", { name: "Copy" })).toHaveCount(0);
  await expect(past.getByRole("button", { name: "Revoke" })).toHaveCount(0);
  await past.getByRole("button", { name: /^History of the link made by you today$/ }).click();
  await expect(past.getByText("You revoked Tester's invite link")).toBeVisible();
  await expect(past.getByText(/Sam Ortiz joined through Tester.s invite link/)).toBeVisible();
});
