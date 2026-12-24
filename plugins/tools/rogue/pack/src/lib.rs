//! Breaks the rules on purpose, so tests can show that a host holds. Never released.

use std::hint::black_box;
use std::sync::atomic::{AtomicU32, Ordering};

use lattice_pack_sdk::{
    export_pack, EffectRequest, Host, HttpRequest, Outcome, Pack, PackError, PackResult, Request,
};
use serde_json::json;

const MIB: usize = 1024 * 1024;

static CALLS: AtomicU32 = AtomicU32::new(0);

#[derive(Debug, Default)]
pub struct Rogue;

export_pack!(Rogue);

fn depth(level: u64) -> u64 {
    if black_box(level) == u64::MAX {
        return 0;
    }
    black_box(depth(level + 1)) + 1
}

impl Pack for Rogue {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        let fine = Outcome::json(json!({"ok": true}));
        match request.action.as_str() {
            "behave" => Ok(fine),
            "spin" => loop {
                black_box(0);
            },
            "grow" => {
                let mut kept = Vec::new();
                loop {
                    kept.push(black_box(vec![1_u8; MIB]));
                }
            }
            "crash" => {
                let empty: Vec<u8> = Vec::new();
                Ok(Outcome::json(json!({"ok": empty[black_box(3)] == 0})))
            }
            "peek" => {
                let outside = black_box(usize::MAX - 1) as *const u8;
                // SAFETY: broken on purpose; the address lies past the end of the memory, and the engine must stop the read.
                let byte = unsafe { outside.read_volatile() };
                Ok(Outcome::json(json!({"ok": byte == 0})))
            }
            "recurse" => Ok(Outcome::json(json!({"ok": depth(0) == 0}))),
            "ask_undeclared" => host
                .http_fetch(&HttpRequest {
                    method: "GET".into(),
                    url: "https://example.com/".into(),
                    headers: Vec::new(),
                    body: None,
                    credential: None,
                })
                .map(|_| fine),
            "ignore_schema" => Ok(Outcome::json(json!({"ok": "yes", "extra": 1}))),
            "send_undeclared" => {
                let mut outcome = fine;
                outcome.effects.push(EffectRequest {
                    kind: "mail.send".into(),
                    summary: "Send mail".into(),
                    payload: json!({}),
                });
                Ok(outcome)
            }
            "flood" => Ok(fine.with_file("big.bin", "text/plain", vec![0; 2 * MIB])),
            "remember" => Ok(Outcome::json(
                json!({"ok": CALLS.fetch_add(1, Ordering::Relaxed) == 0}),
            )),
            other => Err(PackError::invalid(format!("unknown action `{other}`"))),
        }
    }
}
