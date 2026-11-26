// Copyright: Ankitects Pty Ltd and contributors
// License: GNU AGPL, version 3 or later; http://www.gnu.org/licenses/agpl.html

// Creating, renaming and deleting decks from the sidebar. These questions
// are window.prompt/confirm; in the real window they are native sheets
// (desktop/src/js_dialogs.rs), which only the smoke run (bin/anki smoke) sees.

import { expect, type Locator, type Page, test } from "@playwright/test";

/** The sidebar row for a deck by its full name; the row shows only the last part. */
function deckRow(page: Page, name: string): Locator {
    return page.locator("nav.sidebar .row", { has: page.locator(`.name[title="${name}"]`) });
}

interface SeenDialog {
    type?: string;
    message?: string;
    defaultValue?: string;
}

/** Answer the next dialog and record what it asked. `answer` is the text to
 * accept, null to cancel, or "as offered" to accept a prompt's default. */
function answerNextDialog(page: Page, answer: string | null | { asOffered: true }): SeenDialog {
    const seen: SeenDialog = {};
    page.once("dialog", (dialog) => {
        seen.type = dialog.type();
        seen.message = dialog.message();
        seen.defaultValue = dialog.defaultValue();
        if (answer === null) {
            void dialog.dismiss();
        } else {
            void dialog.accept(typeof answer === "string" ? answer : dialog.defaultValue());
        }
    });
    return seen;
}

async function createDeckFromMenu(page: Page): Promise<void> {
    await page.getByRole("button", { name: "More ways to get decks" }).click();
    await page.getByRole("menuitem", { name: "Create Deck" }).click();
}

async function deckMenu(page: Page, name: string, item: string): Promise<void> {
    const row = deckRow(page, name);
    await row.locator("button.gear").click();
    await row.locator(".menu button", { hasText: item }).click();
}

test.describe("deck list actions", () => {
    test("Create Deck asks for a name and opens the new deck", async ({ page }, info) => {
        const name = `Created ${info.project.name} ${Date.now()}`;
        await page.goto("/");
        await expect(deckRow(page, "Default")).toBeVisible();

        const asked = answerNextDialog(page, name);
        await createDeckFromMenu(page);
        await expect(deckRow(page, name)).toBeVisible();
        expect(asked.type).toBe("prompt");
        await expect(deckRow(page, name)).toHaveClass(/current/);

        // It survives a reload, so it is in the collection, not just the list.
        await page.reload();
        await expect(deckRow(page, name)).toBeVisible();
    });

    test("a name with :: makes a subdeck", async ({ page }, info) => {
        const parent = `Parent ${info.project.name} ${Date.now()}`;
        await page.goto("/");
        await expect(deckRow(page, "Default")).toBeVisible();

        answerNextDialog(page, `${parent}::Child`);
        await createDeckFromMenu(page);
        const parentRow = deckRow(page, parent);
        await expect(parentRow).toBeVisible();
        // rslib creates the missing parent collapsed; the sidebar opens it so
        // the new deck shows, right under its parent, by its own name.
        const child = parentRow.locator("xpath=following-sibling::div[1]");
        await expect(child).toHaveClass(/current/);
        await expect(child.locator(".name")).toHaveText("Child");
        await expect(child.locator(".name")).toHaveAttribute("title", `${parent}::Child`);
        await expect(page.getByRole("heading", { level: 1, name: `${parent}::Child` })).toBeVisible();
    });

    test("renaming a subdeck starts from its full name and keeps it in place", async ({ page }, info) => {
        const parent = `Nest ${info.project.name} ${Date.now()}`;
        await page.goto("/");
        await expect(deckRow(page, "Default")).toBeVisible();
        answerNextDialog(page, `${parent}::Old`);
        await createDeckFromMenu(page);
        await expect(deckRow(page, `${parent}::Old`)).toBeVisible();

        const asked = answerNextDialog(page, `${parent}::New`);
        await deckMenu(page, `${parent}::Old`, "Rename");
        const renamed = deckRow(page, `${parent}::New`);
        await expect(renamed).toBeVisible();
        expect(asked.defaultValue).toBe(`${parent}::Old`);
        await expect(deckRow(page, "New")).toHaveCount(0);
        await expect(deckRow(page, parent).locator("xpath=following-sibling::div[1]")).toHaveText(/New/);

        // Accepting the name as offered changes nothing.
        const unchanged = answerNextDialog(page, { asOffered: true });
        await deckMenu(page, `${parent}::New`, "Rename");
        await expect.poll(() => unchanged.defaultValue).toBe(`${parent}::New`);
        await expect(renamed).toBeVisible();
        await expect(deckRow(page, "New")).toHaveCount(0);
    });

    test("cancelling Create Deck, or giving no name, adds nothing", async ({ page }) => {
        await page.goto("/");
        await expect(deckRow(page, "Default")).toBeVisible();
        const rows = page.locator("nav.sidebar .row");
        const before = await rows.count();

        const cancelled = answerNextDialog(page, null);
        await createDeckFromMenu(page);
        await expect.poll(() => cancelled.type).toBe("prompt");

        const blank = answerNextDialog(page, "   ");
        await createDeckFromMenu(page);
        await expect.poll(() => blank.type).toBe("prompt");

        await page.reload();
        await expect(deckRow(page, "Default")).toBeVisible();
        await expect(rows).toHaveCount(before);
    });

    test("Rename and Delete from the deck's menu", async ({ page }, info) => {
        const name = `Doomed ${info.project.name} ${Date.now()}`;
        const renamed = `${name} renamed`;
        await page.goto("/");
        await expect(deckRow(page, "Default")).toBeVisible();
        answerNextDialog(page, name);
        await createDeckFromMenu(page);
        await expect(deckRow(page, name)).toBeVisible();

        const renameAsked = answerNextDialog(page, renamed);
        await deckMenu(page, name, "Rename");
        await expect(deckRow(page, renamed)).toBeVisible();
        await expect(deckRow(page, name)).toHaveCount(0);
        expect(renameAsked.type).toBe("prompt");

        // Declining the question keeps the deck.
        const declined = answerNextDialog(page, null);
        await deckMenu(page, renamed, "Delete");
        await expect.poll(() => declined.type).toBe("confirm");
        expect(declined.message).toContain(renamed);
        await expect(deckRow(page, renamed)).toBeVisible();

        answerNextDialog(page, "");
        await deckMenu(page, renamed, "Delete");
        await expect(deckRow(page, renamed)).toHaveCount(0);
        await page.reload();
        await expect(deckRow(page, "Default")).toBeVisible();
        await expect(deckRow(page, renamed)).toHaveCount(0);
    });
});
