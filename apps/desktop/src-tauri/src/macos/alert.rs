//! NSAlert `beginSheetModalForWindow`, awaited through a oneshot.
#[cfg(feature = "desktop")]
pub async fn confirm_sheet(
    window: &tauri::WebviewWindow,
    title: &str,
    body: &str,
    ok_label: &str,
    destructive: bool,
) -> bool {
    todo!()
}
