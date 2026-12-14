use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::client::ChatClient;
use super::workloads::filler_text;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SlotRoundtrip {
    pub saved_tokens: u64,
    pub restored_tokens: u64,
    pub saved_bytes: u64,
    pub resident_cache_tokens: u64,
    pub restored_cache_tokens: u64,
    pub fresh_token: u64,
    pub restored_token: u64,
    pub save_ms: f64,
    pub restore_ms: f64,
}

impl SlotRoundtrip {
    pub fn verified(&self) -> bool {
        self.saved_tokens > 0
            && self.saved_tokens == self.restored_tokens
            && self.saved_bytes > 0
            && self.restored_cache_tokens > 0
            && self.restored_cache_tokens == self.resident_cache_tokens
            && self.fresh_token == self.restored_token
    }
}

fn count(value: &Value, field: &str) -> Result<u64, String> {
    value[field]
        .as_u64()
        .ok_or_else(|| format!("slot response lacks {field}"))
}

fn reused(value: &Value) -> Result<u64, String> {
    value
        .pointer("/timings/cache_n")
        .and_then(Value::as_u64)
        .ok_or_else(|| "missing reused-token count".into())
}

fn next_token(value: &Value) -> Result<u64, String> {
    let tokens = value["tokens"]
        .as_array()
        .ok_or("completion lacks token IDs")?;
    match tokens.as_slice() {
        [token] => token.as_u64().ok_or_else(|| "invalid next token ID".into()),
        _ => Err("expected exactly one next token ID".into()),
    }
}

pub async fn roundtrip(
    client: &ChatClient,
    salt: &str,
    seed: u64,
) -> Result<SlotRoundtrip, String> {
    let prefix = format!("Passage {salt}\n{}\nEnd passage.\n", filler_text(256));
    let probe = format!("{prefix}The first word of the passage is");
    let generate = |prompt: &str, reuse| json!({"prompt":prompt, "id_slot":0, "n_predict":1, "return_tokens":true, "temperature":0.0, "seed":seed, "cache_prompt":reuse});
    let slot = json!({"filename":"benchmark-slot.bin"});
    client.native("slots/0?action=erase", &json!({})).await?;
    let fresh = client
        .native("completion", &generate(&probe, false))
        .await?;
    let fresh_token = next_token(&fresh)?;
    client.native("slots/0?action=erase", &json!({})).await?;
    client
        .native("completion", &generate(&prefix, false))
        .await?;
    let start = Instant::now();
    let saved = client.native("slots/0?action=save", &slot).await?;
    let save_ms = start.elapsed().as_secs_f64() * 1000.0;
    let saved_tokens = count(&saved, "n_saved")?;
    let resident = client.native("completion", &generate(&probe, true)).await?;
    let resident_cache_tokens = reused(&resident)?;
    if next_token(&resident)? != fresh_token || resident_cache_tokens == 0 {
        return Err("in-memory prefix control failed".into());
    }
    let erased = client.native("slots/0?action=erase", &json!({})).await?;
    if count(&erased, "n_erased")? < saved_tokens {
        return Err("saved slot was not fully erased before restore".into());
    }
    let start = Instant::now();
    let restored = client.native("slots/0?action=restore", &slot).await?;
    let restore_ms = start.elapsed().as_secs_f64() * 1000.0;
    let result = client.native("completion", &generate(&probe, true)).await?;
    Ok(SlotRoundtrip {
        saved_tokens,
        restored_tokens: count(&restored, "n_restored")?,
        saved_bytes: count(&saved, "n_written")?,
        resident_cache_tokens,
        restored_cache_tokens: reused(&result)?,
        fresh_token,
        restored_token: next_token(&result)?,
        save_ms,
        restore_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn success_requires_token_identity_and_reuse_of_saved_state() {
        let sample = SlotRoundtrip {
            saved_tokens: 30,
            restored_tokens: 30,
            saved_bytes: 300,
            restored_cache_tokens: 30,
            resident_cache_tokens: 30,
            fresh_token: 72,
            restored_token: 72,
            save_ms: 2.0,
            restore_ms: 3.0,
        };
        assert!(sample.verified());
        assert!(!SlotRoundtrip {
            restored_token: 71,
            ..sample
        }
        .verified());
        assert!(!SlotRoundtrip {
            restored_cache_tokens: 0,
            ..sample
        }
        .verified());
        assert!(!SlotRoundtrip {
            restored_tokens: 29,
            ..sample
        }
        .verified());
        assert!(next_token(&json!({"content":"same text"})).is_err());
        assert!(next_token(&json!({"tokens":[1,2]})).is_err());
    }
}
