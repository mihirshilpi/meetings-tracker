//! NSAlert `beginSheetModalForWindow:completionHandler:`, awaited through a oneshot.
//!
//! One sheet at a time, app-wide: the pending answer lives in a static slot guarded by an async lock, and the
//! completion block (`block2::RcBlock`) delivers into it. The confirmations that use this (delete meeting, quit while
//! recording) are user-initiated and never overlap in practice; a second caller waits for the first to finish.

#[cfg(feature = "desktop")]
mod sheet {
    use block2::RcBlock;
    use objc2::rc::autoreleasepool;
    use objc2::{MainThreadMarker, msg_send};
    use objc2_app_kit::{NSAlert, NSAlertStyle, NSWindow};
    use objc2_foundation::NSString;
    use parking_lot::Mutex;
    use tokio::sync::oneshot;

    use crate::macos::util::alert_confirmed;

    /// Serialises sheets: held from presentation until the answer arrives.
    static SHEET_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    /// Where the completion handler delivers the `NSModalResponse`.
    static SHEET_REPLY: Mutex<Option<oneshot::Sender<isize>>> = Mutex::new(None);

    fn deliver(response: isize) {
        match SHEET_REPLY.lock().take() {
            Some(tx) => {
                // The receiver is gone only if the awaiting future was dropped; nothing to do then.
                let _ = tx.send(response);
            }
            None => tracing::warn!(response, "alert: sheet answered with nobody waiting"),
        }
    }

    /// Builds the alert and shows it as a sheet on `window` (or app-modal when the window is not visible, since
    /// a sheet on a hidden window would never be seen). Must run on the main thread.
    fn present(
        mtm: MainThreadMarker,
        window: &tauri::WebviewWindow,
        title: &str,
        body: &str,
        ok_label: &str,
        destructive: bool,
    ) {
        autoreleasepool(|_| {
            let alert = NSAlert::new(mtm);
            alert.setMessageText(&NSString::from_str(title));
            alert.setInformativeText(&NSString::from_str(body));
            alert.setAlertStyle(if destructive {
                NSAlertStyle::Critical
            } else {
                NSAlertStyle::Warning
            });
            let ok = alert.addButtonWithTitle(&NSString::from_str(ok_label));
            if destructive {
                ok.setHasDestructiveAction(true);
            }
            // NSAlert binds Escape to a button titled "Cancel".
            alert.addButtonWithTitle(&NSString::from_str("Cancel"));

            let ns_window = match window.ns_window() {
                Ok(ptr) if !ptr.is_null() => ptr.cast::<NSWindow>(),
                Ok(_) | Err(_) => {
                    tracing::warn!(
                        label = window.label(),
                        "alert: no NSWindow; showing app-modal"
                    );
                    deliver(alert.runModal());
                    return;
                }
            };
            // SAFETY: Tauri returns the window's live `NSWindow *`; we are on the main thread, where AppKit
            // objects may be used, and the window outlives this call.
            let ns_window: &NSWindow = unsafe { &*ns_window };
            if !ns_window.isVisible() {
                tracing::debug!(
                    label = window.label(),
                    "alert: window hidden; showing app-modal"
                );
                deliver(alert.runModal());
                return;
            }
            // AppKit copies the block and calls it on the main thread once the sheet ends.
            let completion = RcBlock::new(|response: isize| deliver(response));
            // SAFETY: `-[NSAlert beginSheetModalForWindow:completionHandler:]` takes an `NSWindow *` and a
            // `void (^)(NSModalResponse)` block (`NSModalResponse` is `NSInteger`); `completion` matches.
            unsafe {
                let _: () = msg_send![
                    &*alert,
                    beginSheetModalForWindow: ns_window,
                    completionHandler: &*completion
                ];
            }
        });
    }

    pub(super) async fn confirm(
        window: &tauri::WebviewWindow,
        title: &str,
        body: &str,
        ok_label: &str,
        destructive: bool,
    ) -> bool {
        let _one_at_a_time = SHEET_LOCK.lock().await;
        let (tx, rx) = oneshot::channel();
        *SHEET_REPLY.lock() = Some(tx);

        let (w, t, b, o) = (
            window.clone(),
            title.to_owned(),
            body.to_owned(),
            ok_label.to_owned(),
        );
        let scheduled = window.run_on_main_thread(move || match MainThreadMarker::new() {
            Some(mtm) => present(mtm, &w, &t, &b, &o, destructive),
            None => {
                tracing::error!("alert: run_on_main_thread ran off the main thread");
                SHEET_REPLY.lock().take();
            }
        });
        if let Err(e) = scheduled {
            tracing::warn!(error = %e, "alert: could not reach the main thread");
            SHEET_REPLY.lock().take();
            return false;
        }

        match rx.await {
            Ok(response) => {
                let confirmed = alert_confirmed(response);
                tracing::info!(title, response, confirmed, "alert: answered");
                confirmed
            }
            Err(_) => {
                tracing::warn!(title, "alert: closed without an answer");
                false
            }
        }
    }
}

/// Shows a confirmation sheet on `window` with `ok_label` (the default button, styled destructive when
/// `destructive`) and Cancel. Resolves to `true` only when the user picks `ok_label`; any failure to show the
/// alert is logged and resolves to `false`.
///
/// Dropping the future while the sheet is up leaves the sheet showing; its answer is then discarded (or, if
/// another confirmation started meanwhile, delivered to that one), so callers should await it to completion.
#[cfg(feature = "desktop")]
pub async fn confirm_sheet(
    window: &tauri::WebviewWindow,
    title: &str,
    body: &str,
    ok_label: &str,
    destructive: bool,
) -> bool {
    sheet::confirm(window, title, body, ok_label, destructive).await
}
