// Copyright: Ankitects Pty Ltd and contributors
// License: GNU AGPL, version 3 or later; http://www.gnu.org/licenses/agpl.html

//! Smoke runs: the real window, driven by a script.
//!
//! `anki-desktop --smoke <script.js>` opens the window as usual, runs the
//! script in the shell once the page has loaded, and exits with its verdict:
//! 0 when the script reports success, 1 when it reports a failure, and 2 when
//! it reports nothing within `TIME_LIMIT`. Playwright drives Chromium and
//! WebKit over HTTP; this is the layer that runs in the WKWebView wry creates,
//! with its delegate, the `anki://` scheme and the native dialogs.
//! `bin/anki smoke` runs `desktop/tests/smoke.js` against a fresh collection.
//!
//! The script talks back through `/_desktop/smoke*` commands, refused
//! outside a smoke run: `smokeAnswer` queues the answer for the next confirm
//! or prompt (js_dialogs.rs), `smokeDialogs` lists the dialogs shown so far,
//! `smokeLog` prints a progress line (so a run that stalls shows where), and
//! `smokeDone` ends the run with `{ok, report}`.

use std::path::Path;
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;
use tauri::http::StatusCode;

use crate::desktop_api::json;
use crate::js_dialogs;
use crate::scheme::text;
use crate::scheme::Reply;
use crate::AppState;

pub const TIME_LIMIT: Duration = Duration::from_secs(180);

#[derive(Debug, Deserialize)]
struct Verdict {
    ok: bool,
    #[serde(default)]
    report: String,
}

/// Read the script and make dialogs answer themselves. Called before the
/// window exists; the returned script is evaluated once the shell has loaded.
pub fn prepare(state: &AppState, script: &Path) -> anyhow::Result<String> {
    use anyhow::Context;
    let source = std::fs::read_to_string(script)
        .with_context(|| format!("read smoke script {}", script.display()))?;
    state.set_smoke_mode();
    js_dialogs::enable_test_answers();
    std::thread::spawn(|| {
        std::thread::sleep(TIME_LIMIT);
        eprintln!("smoke: no verdict after {} s", TIME_LIMIT.as_secs());
        std::process::exit(2);
    });
    Ok(source)
}

/// The window of a smoke run is never shown, so WebKit treats its page as
/// hidden: it throttles the page's timers until they barely fire and lets
/// App Nap suspend its process, and the script's waits stall (twenty 50 ms
/// sleeps did not finish in three minutes). Turn both off. These are WebKit
/// SPI on WKPreferences, so a WebKit without them is reported and skipped.
///
/// # Safety
/// `webview` must be the window's WKWebView, on the main thread.
#[cfg(target_os = "macos")]
pub unsafe fn keep_hidden_page_running(webview: *mut std::ffi::c_void) {
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::runtime::Bool;
    use objc2::runtime::MessageReceiver;
    use objc2::sel;

    let webview = &*(webview as *const AnyObject);
    let config: Retained<AnyObject> = msg_send![webview, configuration];
    let preferences: Retained<AnyObject> = msg_send![&*config, preferences];
    for selector in [
        sel!(_setHiddenPageDOMTimerThrottlingEnabled:),
        sel!(_setPageVisibilityBasedProcessSuppressionEnabled:),
    ] {
        let known: bool = msg_send![&*preferences, respondsToSelector: selector];
        if known {
            let () = (&*preferences).send_message(selector, (Bool::NO,));
        } else {
            eprintln!(
                "smoke: this WebKit has no {}",
                selector.name().to_string_lossy()
            );
        }
    }
}

pub fn handle(state: &AppState, cmd: &str, body: &[u8]) -> Reply {
    if !state.in_smoke_mode() {
        return text(
            StatusCode::FORBIDDEN,
            format!("{cmd} is only available in a smoke run"),
        );
    }
    match cmd {
        "smokeAnswer" => match serde_json::from_slice::<js_dialogs::TestAnswer>(body) {
            Ok(answer) => {
                js_dialogs::queue_test_answer(answer);
                json(Value::Null)
            }
            Err(err) => text(StatusCode::BAD_REQUEST, err.to_string()),
        },
        "smokeDialogs" => json(serde_json::to_value(js_dialogs::test_dialog_log()).expect("json")),
        "smokeLog" => {
            eprintln!("smoke: {}", String::from_utf8_lossy(body));
            json(Value::Null)
        }
        "smokeDone" => match serde_json::from_slice::<Verdict>(body) {
            Ok(verdict) => {
                eprintln!("{}", verdict.report);
                eprintln!("smoke: {}", if verdict.ok { "passed" } else { "FAILED" });
                state.exit_with(if verdict.ok { 0 } else { 1 });
                json(Value::Null)
            }
            Err(err) => text(StatusCode::BAD_REQUEST, err.to_string()),
        },
        _ => text(
            StatusCode::NOT_FOUND,
            format!("unknown smoke command: {cmd}"),
        ),
    }
}
