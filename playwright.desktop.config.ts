// Copyright: Ankitects Pty Ltd and contributors
// License: GNU AGPL, version 3 or later; http://www.gnu.org/licenses/agpl.html

// End-to-end tests for the desktop shell (desktop/ + ts/lib/desktop), run
// against `anki-desktop --serve`, which exposes the same routes as the
// anki:// scheme over loopback HTTP with a fresh, seeded collection.

import { defineConfig, devices } from "@playwright/test";

const PORT = process.env.ANKI_DESKTOP_PORT ?? "40100";

export default defineConfig({
    testDir: "./ts/tests/desktop",
    outputDir: "./out/e2e-desktop-report/",
    fullyParallel: false,
    workers: 1,
    forbidOnly: !!process.env.CI,
    retries: 0,
    reporter: process.env.CI
        ? [["github"], ["html", { open: "never", outputFolder: "out/e2e-desktop-report" }]]
        : "list",
    use: {
        baseURL: `http://127.0.0.1:${PORT}`,
        trace: "retain-on-failure",
        screenshot: "only-on-failure",
    },
    // WebKit is the engine the real window uses; Chromium is kept for its
    // tooling. ANKI_E2E_BROWSERS=chromium (or webkit) runs one of them.
    //
    // WebKit runs as two projects, so two browser instances: one instance
    // stops loading pages at about its 64th test (the connection opens, the
    // request is never sent), whichever spec that is. Each project gets its
    // own worker and browser; the split is by file name, so zz-first-run.spec
    // still runs last.
    projects: [
        { name: "chromium", use: { ...devices["Desktop Chrome"] } },
        { name: "webkit", testMatch: /\/[a-m][^/]*\.spec\.ts$/, use: { ...devices["Desktop Safari"] } },
        { name: "webkit-2", testMatch: /\/[n-z][^/]*\.spec\.ts$/, use: { ...devices["Desktop Safari"] } },
    ].filter((project) => {
        const wanted = process.env.ANKI_E2E_BROWSERS;
        return !wanted || wanted.split(",").some((name) => project.name.split("-")[0] === name);
    }),
    webServer: {
        command: `bin/anki serve ${PORT} --fresh`,
        url: `http://127.0.0.1:${PORT}/_anki/readyz`,
        timeout: 300_000,
        reuseExistingServer: process.env.ANKI_E2E_REUSE_SERVER === "1",
        stdout: "pipe",
        stderr: "pipe",
    },
});
