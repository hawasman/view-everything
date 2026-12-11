//! Export actions: a native save dialog, then the file written off the UI thread, then a toast.

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::{App, Window};
use std::io;
use std::path::{Path, PathBuf};

/// Asks where to save `name`, runs `write` there on a background thread and reports the result.
/// Where the platform has no save dialog the file goes to the Downloads folder (else home).
pub fn save(window: &mut Window, cx: &mut App, name: &str, write: impl FnOnce(&Path) -> io::Result<()> + Send + 'static) {
    let dir = dirs::download_dir().or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from("."));
    let asked = cx.prompt_for_new_path(&dir, Some(name));
    let fallback = dir.join(name);
    window
        .spawn(cx, async move |cx| {
            let path = match asked.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(_)) => fallback,
            };
            let shown = path.display().to_string();
            let result = cx.background_executor().spawn(async move { write(&path) }).await;
            cx.update(|window, cx| {
                let note = match result {
                    Ok(()) => Notification::info(format!("Exported to {shown}")),
                    Err(e) => Notification::error(format!("Could not export to {shown}: {e}")),
                };
                window.push_notification(note, cx);
            })
            .ok();
        })
        .detach();
}
