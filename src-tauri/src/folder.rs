use tauri::AppHandle;
use tauri_plugin_dialog::DialogExt;

pub async fn select_folder(app: AppHandle) -> Result<Option<String>, String> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    app.dialog().file().pick_folder(move |selection| {
        let _ = sender.send(selection);
    });
    receiver
        .await
        .map_err(|error| error.to_string())?
        .map(|selection| {
            let path = selection.into_path().map_err(|error| error.to_string())?;
            path.into_os_string()
                .into_string()
                .map_err(|_| "The selected path is not valid UTF-8".to_string())
        })
        .transpose()
}
