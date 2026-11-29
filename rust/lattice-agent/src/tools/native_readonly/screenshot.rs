use base64::Engine;
use serde_json::{json, Value};

use super::bridge::bridge_get;
use crate::tools::sandbox::ToolError;

pub async fn computer_screenshot() -> Result<Value, ToolError> {
    if let Some(data) = bridge_get("/ui/screenshot").await? {
        let b64 = data
            .get("screenshot_b64")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let mut out = data.as_object().cloned().unwrap_or_default();
        out.insert(
            "bytes".into(),
            json!(data
                .get("bytes")
                .and_then(Value::as_u64)
                .unwrap_or(b64.len() as u64)),
        );
        out.insert(
            "format".into(),
            json!(data.get("format").and_then(Value::as_str).unwrap_or("png")),
        );
        out.insert(
            "screen_width".into(),
            json!(data
                .get("screen_width")
                .and_then(Value::as_u64)
                .unwrap_or(0)),
        );
        out.insert(
            "screen_height".into(),
            json!(data
                .get("screen_height")
                .and_then(Value::as_u64)
                .unwrap_or(0)),
        );
        out.insert("screenshot_b64".into(), json!(b64));
        out.insert("mode".into(), json!("bridge"));
        return Ok(Value::Object(out));
    }
    if !cfg!(target_os = "macos") {
        return Err(ToolError::tool(
            "스크린샷 불가: macOS 전용 screencapture 또는 pyautogui 필요",
        ));
    }
    let dir = std::env::temp_dir().join(format!("lattice-shot-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| ToolError::tool(e.to_string()))?;
    let target = dir.join(format!(
        "{}.png",
        crate::kernel::runs::token_urlsafe(8).map_err(|e| ToolError::tool(e.to_string()))?
    ));
    let mut command = tokio::process::Command::new("/usr/sbin/screencapture");
    command
        .args(["-x", "-t", "png"])
        .arg(&target)
        .kill_on_drop(true);
    let output = tokio::time::timeout(std::time::Duration::from_secs(10), command.output())
        .await
        .map_err(|_| ToolError::tool("screencapture timed out"))?
        .map_err(|e| ToolError::tool(format!("screencapture 실패: {e}")))?;
    if !output.status.success() {
        return Err(ToolError::tool(format!(
            "screencapture 실패: {}",
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    let bytes = std::fs::read(&target).map_err(|e| ToolError::tool(e.to_string()))?;
    std::fs::remove_file(&target).map_err(|e| ToolError::tool(e.to_string()))?;
    Ok(json!({
        "screenshot_b64": base64::engine::general_purpose::STANDARD.encode(&bytes),
        "format": "png",
        "bytes": bytes.len(),
        "screen_width": 0,
        "screen_height": 0,
        "mode": "screencapture",
    }))
}

pub async fn computer_status() -> Result<Value, ToolError> {
    match bridge_get("/ui/status").await {
        Ok(Some(data)) => {
            let mut out = data.as_object().cloned().unwrap_or_default();
            out.insert("available".into(), json!(true));
            out.insert("mode".into(), json!("bridge"));
            Ok(Value::Object(out))
        }
        Ok(None) => {
            Ok(json!({"available": false, "reason": "no loopback computer bridge is configured"}))
        }
        Err(error) => Ok(json!({"available": false, "mode": "bridge", "reason": error.message})),
    }
}
