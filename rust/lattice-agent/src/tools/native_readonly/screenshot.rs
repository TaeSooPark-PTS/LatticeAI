use super::bridge::bridge_get;
use crate::tools::sandbox::ToolError;
use lattice_harness_api::{ActionCode, ActionableError};
use serde_json::{json, Value};

pub async fn computer_screenshot() -> Result<Value, ToolError> {
    let error = ActionableError::new(ActionCode::PolicyDenied)
        .with_detail("Configure a governed capture backend with mandatory AX redaction");
    Err(ToolError::tool(json!(error).to_string()))
}

#[cfg(test)]
#[tokio::test]
async fn screenshot_requires_gateway() {
    let error = computer_screenshot().await.unwrap_err();
    assert!(serde_json::from_str::<ActionableError>(&error.message).is_ok());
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
