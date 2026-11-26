// Copyright: Ankitects Pty Ltd and contributors
// License: GNU AGPL, version 3 or later; http://www.gnu.org/licenses/agpl.html

//! `alert()`, `confirm()` and `prompt()` in the window.
//!
//! WKWebView only shows these when its UI delegate implements the matching
//! panel methods, and wry's delegate implements none of them. Without them
//! `alert()` returns at once, `confirm()` returns false and `prompt()` returns
//! null, so every question the shell or an embedded page asks (Create Deck,
//! Rename, Delete, ...) is silently answered "no". `install` adds the three
//! methods to wry's delegate class and shows each as an NSAlert sheet on the
//! window, as Safari does.
//!
//! Smoke runs (smoke.rs) answer the dialogs themselves: `queue_test_answer`
//! lines up the answer for the next confirm or prompt, which is then given
//! through the same completion path without showing the sheet, and
//! `test_dialog_log` lists what was asked.

use std::collections::VecDeque;
use std::sync::Mutex;

use serde::Deserialize;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Alert,
    Confirm,
    Prompt,
}

/// How a smoke run answers the next confirm or prompt.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TestAnswer {
    pub accept: bool,
    /// Typed into a prompt's field before OK; absent keeps the default text.
    #[serde(default)]
    pub text: Option<String>,
}

/// One dialog a smoke run saw, and how it was answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ShownDialog {
    pub kind: Kind,
    pub message: String,
    pub accepted: bool,
}

#[derive(Default)]
struct TestDialogs {
    enabled: bool,
    answers: VecDeque<TestAnswer>,
    shown: Vec<ShownDialog>,
}

static TEST_DIALOGS: Mutex<TestDialogs> = Mutex::new(TestDialogs {
    enabled: false,
    answers: VecDeque::new(),
    shown: Vec::new(),
});

fn test_dialogs() -> std::sync::MutexGuard<'static, TestDialogs> {
    TEST_DIALOGS.lock().unwrap_or_else(|e| e.into_inner())
}

/// From now on dialogs answer themselves instead of waiting for a person.
pub fn enable_test_answers() {
    test_dialogs().enabled = true;
}

pub fn queue_test_answer(answer: TestAnswer) {
    test_dialogs().answers.push_back(answer);
}

pub fn test_dialog_log() -> Vec<ShownDialog> {
    test_dialogs().shown.clone()
}

/// The answer a smoke run gives this dialog, or None when a person answers.
/// An alert only has OK and takes no queued answer; a question with nothing
/// queued is cancelled, so an unexpected one cannot go through by accident.
fn test_answer(kind: Kind, message: &str) -> Option<TestAnswer> {
    let mut dialogs = test_dialogs();
    if !dialogs.enabled {
        return None;
    }
    let answer = match kind {
        Kind::Alert => TestAnswer {
            accept: true,
            text: None,
        },
        Kind::Confirm | Kind::Prompt => dialogs.answers.pop_front().unwrap_or(TestAnswer {
            accept: false,
            text: None,
        }),
    };
    eprintln!(
        "smoke: {kind:?} {message:?} -> {}",
        if answer.accept { "OK" } else { "Cancel" }
    );
    dialogs.shown.push(ShownDialog {
        kind,
        message: message.to_string(),
        accepted: answer.accept,
    });
    Some(answer)
}

#[cfg(target_os = "macos")]
pub use mac::install;

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::c_void;
    use std::ffi::CStr;

    use block2::Block;
    use block2::RcBlock;
    use objc2::ffi::class_addMethod;
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::AnyClass;
    use objc2::runtime::AnyObject;
    use objc2::runtime::Bool;
    use objc2::runtime::Imp;
    use objc2::runtime::Sel;
    use objc2::sel;
    use objc2_app_kit::NSAlert;
    use objc2_app_kit::NSAlertFirstButtonReturn;
    use objc2_app_kit::NSAlertSecondButtonReturn;
    use objc2_app_kit::NSModalResponse;
    use objc2_app_kit::NSTextField;
    use objc2_app_kit::NSWindow;
    use objc2_foundation::ns_string;
    use objc2_foundation::MainThreadMarker;
    use objc2_foundation::NSSize;
    use objc2_foundation::NSString;

    use super::test_answer;
    use super::Kind;

    /// What the person chose; `text` is the prompt field's contents.
    struct Choice {
        accepted: bool,
        text: Option<Retained<NSString>>,
    }

    /// Give the web view's UI delegate the three JavaScript panels. `webview`
    /// is the WKWebView (`PlatformWebview::inner`). Must run on the main
    /// thread.
    ///
    /// # Safety
    /// `webview` must point to a live WKWebView.
    pub unsafe fn install(webview: *mut c_void) {
        let webview = &*(webview as *const AnyObject);
        let delegate: Option<Retained<AnyObject>> = msg_send![webview, UIDelegate];
        let Some(delegate) = delegate else {
            eprintln!("js dialogs: the web view has no UI delegate");
            return;
        };
        let class = delegate.class();
        add_method(
            class,
            sel!(webView:runJavaScriptAlertPanelWithMessage:initiatedByFrame:completionHandler:),
            std::mem::transmute::<
                unsafe extern "C-unwind" fn(
                    &AnyObject,
                    Sel,
                    &AnyObject,
                    &NSString,
                    &AnyObject,
                    &Block<dyn Fn()>,
                ),
                Imp,
            >(run_alert),
            c"v@:@@@@?",
        );
        add_method(
            class,
            sel!(webView:runJavaScriptConfirmPanelWithMessage:initiatedByFrame:completionHandler:),
            std::mem::transmute::<
                unsafe extern "C-unwind" fn(
                    &AnyObject,
                    Sel,
                    &AnyObject,
                    &NSString,
                    &AnyObject,
                    &Block<dyn Fn(Bool)>,
                ),
                Imp,
            >(run_confirm),
            c"v@:@@@@?",
        );
        add_method(
            class,
            sel!(webView:runJavaScriptTextInputPanelWithPrompt:defaultText:initiatedByFrame:completionHandler:),
            std::mem::transmute::<
                unsafe extern "C-unwind" fn(
                    &AnyObject,
                    Sel,
                    &AnyObject,
                    &NSString,
                    *const NSString,
                    &AnyObject,
                    &Block<dyn Fn(*mut NSString)>,
                ),
                Imp,
            >(run_prompt),
            c"v@:@@@@@?",
        );
        // WebKit reads which panels a delegate offers when the delegate is
        // set, so set it again now that it offers more.
        let _: () = msg_send![webview, setUIDelegate: None::<&AnyObject>];
        let _: () = msg_send![webview, setUIDelegate: Some(&*delegate)];
    }

    /// Adds the method unless the class already has one (a later wry may).
    unsafe fn add_method(class: &AnyClass, sel: Sel, imp: Imp, types: &CStr) {
        if class.instance_method(sel).is_some() {
            return;
        }
        let added = class_addMethod(
            class as *const AnyClass as *mut AnyClass,
            sel,
            imp,
            types.as_ptr(),
        );
        if !added.as_bool() {
            eprintln!("js dialogs: could not add {sel}");
        }
    }

    unsafe extern "C-unwind" fn run_alert(
        _this: &AnyObject,
        _cmd: Sel,
        webview: &AnyObject,
        message: &NSString,
        _frame: &AnyObject,
        done: &Block<dyn Fn()>,
    ) {
        let done = done.copy();
        present(webview, Kind::Alert, message, None, move |_| done.call(()));
    }

    unsafe extern "C-unwind" fn run_confirm(
        _this: &AnyObject,
        _cmd: Sel,
        webview: &AnyObject,
        message: &NSString,
        _frame: &AnyObject,
        done: &Block<dyn Fn(Bool)>,
    ) {
        let done = done.copy();
        present(webview, Kind::Confirm, message, None, move |choice| {
            done.call((Bool::new(choice.accepted),))
        });
    }

    unsafe extern "C-unwind" fn run_prompt(
        _this: &AnyObject,
        _cmd: Sel,
        webview: &AnyObject,
        message: &NSString,
        default_text: *const NSString,
        _frame: &AnyObject,
        done: &Block<dyn Fn(*mut NSString)>,
    ) {
        let done = done.copy();
        present(
            webview,
            Kind::Prompt,
            message,
            default_text.as_ref(),
            move |choice| match (choice.accepted, &choice.text) {
                (true, Some(text)) => done.call((Retained::as_ptr(text) as *mut NSString,)),
                _ => done.call((std::ptr::null_mut(),)),
            },
        );
    }

    /// Show the question as a sheet on the web view's window (or app-modal
    /// when it has none) and call `finish` once with the choice.
    fn present(
        webview: &AnyObject,
        kind: Kind,
        message: &NSString,
        default_text: Option<&NSString>,
        finish: impl Fn(Choice) + 'static,
    ) {
        let Some(mtm) = MainThreadMarker::new() else {
            finish(Choice {
                accepted: false,
                text: None,
            });
            return;
        };
        let alert = NSAlert::new(mtm);
        alert.setMessageText(message);
        alert.addButtonWithTitle(ns_string!("OK"));
        if kind != Kind::Alert {
            alert.addButtonWithTitle(ns_string!("Cancel"));
        }
        let field = (kind == Kind::Prompt).then(|| {
            let field =
                NSTextField::textFieldWithString(default_text.unwrap_or(ns_string!("")), mtm);
            field.setFrameSize(NSSize::new(300.0, 24.0));
            alert.setAccessoryView(Some(&field));
            alert.window().setInitialFirstResponder(Some(&field));
            field
        });

        let answer = test_answer(kind, &message.to_string());
        let field_for_finish = field.clone();
        let on_end = RcBlock::new(move |response: NSModalResponse| {
            finish(Choice {
                accepted: response == NSAlertFirstButtonReturn,
                text: field_for_finish.as_ref().map(|f| f.stringValue()),
            })
        });

        // A smoke run answers without putting anything on screen, so it can
        // run while someone works. (Ending a real sheet straight away is also
        // unreliable: a sheet begun while the last one is still animating out
        // is queued, and the end misses it.)
        if let Some(answer) = answer {
            if let (Some(field), Some(text)) = (&field, &answer.text) {
                field.setStringValue(&NSString::from_str(text));
            }
            on_end.call((response_for(answer.accept),));
            return;
        }
        let window: Option<Retained<NSWindow>> = unsafe { msg_send![webview, window] };
        match window {
            Some(window) => {
                alert.beginSheetModalForWindow_completionHandler(&window, Some(&on_end))
            }
            None => on_end.call((alert.runModal(),)),
        }
    }

    fn response_for(accept: bool) -> NSModalResponse {
        if accept {
            NSAlertFirstButtonReturn
        } else {
            NSAlertSecondButtonReturn
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One test, because the answers are process-wide.
    #[test]
    fn smoke_answers_are_used_in_order_and_logged() {
        assert_eq!(
            test_answer(Kind::Prompt, "before"),
            None,
            "a person answers"
        );
        enable_test_answers();
        queue_test_answer(TestAnswer {
            accept: true,
            text: Some("Spanish".into()),
        });
        queue_test_answer(TestAnswer {
            accept: false,
            text: None,
        });
        assert_eq!(
            test_answer(Kind::Alert, "note").map(|a| a.accept),
            Some(true),
            "an alert takes no queued answer"
        );
        assert_eq!(
            test_answer(Kind::Prompt, "Name?"),
            Some(TestAnswer {
                accept: true,
                text: Some("Spanish".into())
            })
        );
        assert_eq!(
            test_answer(Kind::Confirm, "Delete?").map(|a| a.accept),
            Some(false)
        );
        assert_eq!(
            test_answer(Kind::Confirm, "unexpected").map(|a| a.accept),
            Some(false),
            "nothing queued: cancel"
        );
        let log = test_dialog_log();
        assert_eq!(
            log.iter()
                .map(|d| (d.kind, d.message.as_str(), d.accepted))
                .collect::<Vec<_>>(),
            vec![
                (Kind::Alert, "note", true),
                (Kind::Prompt, "Name?", true),
                (Kind::Confirm, "Delete?", false),
                (Kind::Confirm, "unexpected", false),
            ]
        );
    }
}
