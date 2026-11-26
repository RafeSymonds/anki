// Copyright: Ankitects Pty Ltd and contributors
// License: GNU AGPL, version 3 or later; http://www.gnu.org/licenses/agpl.html

// The smoke run: evaluated in the real window's shell by
// `anki-desktop --smoke desktop/tests/smoke.js` (see desktop/src/smoke.rs),
// against the fresh seeded collection `bin/anki smoke` makes. It checks what
// only the real WKWebView can show, such as the native alert/confirm/prompt
// sheets behind Create Deck, and walks the main screens once. The
// Playwright specs in ts/tests/desktop cover behaviour in depth.
//
// Plain JavaScript: nothing bundles it. Each check is independent; one
// failure is reported and the rest still run.

(async () => {
    const results = [];
    let failed = false;

    const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

    async function desktop(command, body) {
        const response = await fetch(`/_desktop/${command}`, {
            method: "POST",
            body: body === undefined ? "" : JSON.stringify(body),
        });
        if (!response.ok) {
            throw new Error(`${command}: ${response.status} ${await response.text()}`);
        }
        return response.json();
    }

    /** The answer the next confirm or prompt gets. */
    const answer = (accept, text) => desktop("smokeAnswer", { accept, text });

    async function waitFor(what, find, timeout = 15_000) {
        const start = Date.now();
        for (;;) {
            const found = find();
            if (found) {
                return found;
            }
            if (Date.now() - start > timeout) {
                throw new Error(`timed out waiting for ${what}`);
            }
            await sleep(50);
        }
    }

    const text = (element) => (element?.textContent ?? "").trim();

    function buttonNamed(name, root = document) {
        return [...root.querySelectorAll("button")].find((b) => text(b) === name);
    }

    const deckRows = () => [...document.querySelectorAll("nav.sidebar .row")];
    const deckRow = (name) => deckRows().find((row) => text(row.querySelector(".name")) === name);

    /**
     * A progress line in the log, so a run that stalls shows where. Only at
     * check boundaries: requests wake a throttled page, so logging inside
     * waits would hide the stall the first check is there to catch.
     */
    const log = (line) => fetch("/_desktop/smokeLog", { method: "POST", body: line });

    async function check(name, run) {
        await log(`start ${name}`);
        try {
            await run();
            results.push(`ok    ${name}`);
        } catch (error) {
            failed = true;
            results.push(`FAIL  ${name}: ${error?.message ?? error}`);
        }
        await log(results.at(-1));
    }

    function expectEqual(actual, expected, what) {
        if (actual !== expected) {
            throw new Error(`${what}: expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`);
        }
    }

    async function openAddMenuItem(label) {
        document.querySelector("button[aria-label='More ways to get decks']").click();
        const item = await waitFor(
            `the "${label}" menu item`,
            () => [...document.querySelectorAll("[role=menuitem]")].find((b) => text(b) === label),
        );
        item.click();
    }

    async function deckMenuItem(deck, label) {
        const row = await waitFor(`the ${deck} row`, () => deckRow(deck));
        row.querySelector("button.gear").click();
        const item = await waitFor(`${label} in the ${deck} menu`, () => buttonNamed(label, row));
        item.click();
    }

    const dialogs = () => desktop("smokeDialogs");

    /** Wait until more than `count` dialogs have been shown; returns the latest. */
    async function nextDialog(count) {
        const start = Date.now();
        for (;;) {
            const shown = await dialogs();
            if (shown.length > count) {
                return shown.at(-1);
            }
            if (Date.now() - start > 15_000) {
                throw new Error("timed out waiting for a dialog");
            }
            await sleep(50);
        }
    }

    await check("timers run although the window is hidden", async () => {
        // WebKit throttles a hidden page until its timers barely fire, and
        // every wait here polls with one (smoke.rs keep_hidden_page_running).
        const start = Date.now();
        for (let i = 0; i < 20; i++) {
            await sleep(50);
        }
        const took = Date.now() - start;
        if (took > 10_000) {
            throw new Error(`twenty 50 ms sleeps took ${took} ms`);
        }
    });

    await check("the shell lists the seeded decks", async () => {
        await waitFor("the Default and Demo decks", () => deckRow("Default") && deckRow("Demo"), 30_000);
    });

    await check("alert, confirm and prompt reach the native dialog code", async () => {
        const before = (await dialogs()).length;
        await answer(true, "typed");
        expectEqual(prompt("Smoke prompt", "default"), "typed", "prompt with typed text");
        await answer(true);
        expectEqual(prompt("Smoke prompt kept", "default"), "default", "prompt keeping its default");
        await answer(false);
        expectEqual(prompt("Smoke prompt cancelled", "default"), null, "cancelled prompt");
        await answer(true);
        expectEqual(confirm("Smoke confirm"), true, "accepted confirm");
        await answer(false);
        expectEqual(confirm("Smoke confirm declined"), false, "declined confirm");
        alert("Smoke alert");
        const shown = (await dialogs()).slice(before).map((d) => `${d.kind}:${d.message}`);
        expectEqual(
            shown.join(" | "),
            [
                "prompt:Smoke prompt",
                "prompt:Smoke prompt kept",
                "prompt:Smoke prompt cancelled",
                "confirm:Smoke confirm",
                "confirm:Smoke confirm declined",
                "alert:Smoke alert",
            ].join(" | "),
            "dialogs shown",
        );
    });

    const deck = `Smoke ${Date.now()}`;

    await check("Create Deck asks for a name and opens the new deck", async () => {
        const count = (await dialogs()).length;
        await answer(true, deck);
        await openAddMenuItem("Create Deck");
        expectEqual((await nextDialog(count)).kind, "prompt", "the question");
        const row = await waitFor(`the ${deck} row`, () => deckRow(deck));
        await waitFor(`${deck} to be the current deck`, () => row.classList.contains("current"));
    });

    await check("cancelling Create Deck adds nothing", async () => {
        const count = deckRows().length;
        const asked = (await dialogs()).length;
        await answer(false);
        await openAddMenuItem("Create Deck");
        await nextDialog(asked);
        await sleep(500);
        expectEqual(deckRows().length, count, "decks in the list");
    });

    await check("Rename gives the deck a new name", async () => {
        await answer(true, `${deck} renamed`);
        await deckMenuItem(deck, "Rename");
        await waitFor("the renamed row", () => deckRow(`${deck} renamed`));
        expectEqual(deckRow(deck), undefined, "the old name");
    });

    await check("Delete asks first and removes the deck", async () => {
        const name = `${deck} renamed`;
        const before = (await dialogs()).length;
        await answer(false);
        await deckMenuItem(name, "Delete");
        await nextDialog(before);
        await sleep(500);
        if (!deckRow(name)) {
            throw new Error("declining the question deleted the deck");
        }
        const count = (await dialogs()).length;
        await answer(true);
        await deckMenuItem(name, "Delete");
        const asked = await nextDialog(count);
        await waitFor("the row to go", () => !deckRow(name));
        expectEqual(asked.kind, "confirm", "the question");
        if (!asked.message.includes(name)) {
            throw new Error(`the question did not name the deck: ${asked.message}`);
        }
    });

    await check("studying shows a card, its answer and the next card", async () => {
        // Selecting a deck ends by showing its overview, which would replace
        // a review started any sooner; the row turns current at that moment.
        if (!deckRow("Default").classList.contains("current")) {
            deckRow("Default").click();
            await waitFor("Default to be the current deck", () => deckRow("Default").classList.contains("current"));
        }
        (await waitFor("Study Now", () => buttonNamed("Study Now"))).click();
        const frame = await waitFor("the card frame", () => document.querySelector("iframe[title=card]"));
        const qa = () => frame.contentDocument?.querySelector("#qa");
        await waitFor("a question", () => text(qa()).includes("What is the capital of country"));
        const question = text(qa());
        (await waitFor("Show Answer", () => document.querySelector("button.show-answer"))).click();
        await waitFor("the answer", () => text(qa()).includes("City"));
        (await waitFor("Good", () => document.querySelector("button.ease3"))).click();
        await waitFor("the next question", () => {
            const now = text(qa());
            return now.includes("What is the capital") && now !== question;
        });
        document.querySelector("header button.back, button.back").click();
    });

    await check("Add opens the note editor", async () => {
        (await waitFor("the Add button", () => buttonNamed("Add"))).click();
        const frame = await waitFor("the editor frame", () => document.querySelector("iframe[title=editor]"));
        await waitFor(
            "the editor's fields",
            () => frame.contentDocument?.querySelector(".field-container"),
            30_000,
        );
        document.querySelector("button.back").click();
    });

    await log("reporting");
    await desktop("smokeDone", { ok: !failed, report: results.join("\n") });
})().catch((error) =>
    fetch("/_desktop/smokeDone", {
        method: "POST",
        body: JSON.stringify({ ok: false, report: `FAIL  the script stopped: ${error?.stack ?? error}` }),
    })
);
