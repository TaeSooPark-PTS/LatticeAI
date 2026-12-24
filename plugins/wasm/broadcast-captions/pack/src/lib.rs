use lattice_pack_sdk::{export_pack, input, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Deserialize;

#[derive(Debug, Default)]
pub struct BroadcastCaptions;

export_pack!(BroadcastCaptions);

use broadcast_captions as lib;
use serde_json::json;
#[derive(Deserialize)]
struct Input {
    text: String,
}
impl Pack for BroadcastCaptions {
    const MANIFEST: &'static str = include_str!("../pack.json");
    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        let bad = || PackError::invalid("invalid subtitles");
        if request.action == "pop_on" {
            #[derive(Deserialize)]
            struct Lines {
                lines: Vec<String>,
            }
            let lines: Lines = input(request)?;
            return Outcome::of(
                &json!({"result":lib::pop_on(&lines.lines.iter().map(String::as_str).collect::<Vec<_>>()).ok_or_else(bad)?}),
            );
        }
        if request.action == "import" {
            let bytes = lattice_pack_sdk::read_all(
                host,
                request.blob("document").ok_or_else(bad)?,
                16000000,
            )?;
            let text = std::str::from_utf8(&bytes)
                .map_err(|_| bad())?
                .trim_start_matches('\u{feff}')
                .replace("\r\n", "\n");
            let vtt = text.starts_with("WEBVTT");
            let mut result = vec![];
            let mut warnings = vec![];
            for (index, block) in text.trim().split("\n\n").enumerate() {
                if vtt
                    && (index == 0
                        || matches!(block.split_whitespace().next(), Some("NOTE" | "STYLE")))
                {
                    continue;
                }
                if let Some(cue) = parse(block, vtt) {
                    result.push(cue)
                } else {
                    warnings.push(json!({"index":index,"reason":"invalid cue"}))
                }
            }
            if result.is_empty() {
                return Err(bad());
            }
            return Outcome::of(&json!({"result":result,"warnings":warnings}));
        }
        if request.action == "export" {
            #[derive(Deserialize)]
            struct Options {
                format: String,
                width: usize,
                cps: u32,
                rate: (u32, u32),
                document: Option<String>,
            }
            let Options {
                format,
                width,
                cps,
                rate,
                document,
            } = input(request)?;
            let vtt = match format.as_str() {
                "vtt" => true,
                "srt" => false,
                _ => return Err(bad()),
            };
            let data = if let Some(id) = document {
                let blob = host.document_open(&id, "timecodes")?;
                serde_json::from_slice(&lattice_pack_sdk::read_all(host, &blob, 16000000)?)
                    .map_err(|_| bad())?
            } else {
                request.input["tracks"].clone()
            };
            let mut files = vec![];
            let mut warnings = vec![];
            let mut counts = std::collections::BTreeMap::new();
            for (lang, rows) in data.as_object().ok_or_else(bad)? {
                if lang.is_empty() || !lang.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
                {
                    warnings.push(json!({"language":lang,"reason":"invalid language"}));
                    continue;
                }
                let Some(rows) = rows.as_array().filter(|r| !r.is_empty()) else {
                    warnings.push(json!({"language":lang,"reason":"missing cues"}));
                    continue;
                };
                let mut cues = vec![];
                let millis = rows.iter().any(|r| r.get("start_ms").is_some());
                let frame_rate = rate;
                let rate = if millis { (1000, 1) } else { rate };
                for (index, row) in rows.iter().enumerate() {
                    let time = |key: &str| {
                        if let Some(ms) = row[format!("{key}_ms")].as_u64() {
                            return Some(ms);
                        }
                        let frame = row[format!("{key}_frame")].as_u64()?;
                        if !millis {
                            return Some(frame);
                        }
                        let (n, d) = frame_rate;
                        if n == 0 || d == 0 {
                            return None;
                        }
                        u64::try_from(
                            (u128::from(frame) * 1000 * u128::from(d) + u128::from(n) / 2)
                                / u128::from(n),
                        )
                        .ok()
                    };
                    let cue = lib::Cue {
                        start_frame: time("start").unwrap_or(u64::MAX),
                        end_frame: time("end").unwrap_or_default(),
                        text: row["text"].as_str().unwrap_or_default(),
                    };
                    match lib::export(std::slice::from_ref(&cue), rate, width, cps, vtt) {
                        None => warnings
                            .push(json!({"language":lang,"index":index,"reason":"invalid cue"})),
                        Some((_, w)) => {
                            if !w.is_empty() {
                                warnings.push(json!({"language":lang,"index":index,"reason":"CPS"}))
                            }
                            cues.push(cue)
                        }
                    }
                }
                if cues.is_empty() {
                    continue;
                }
                let (body, _) = lib::export(&cues, rate, width, cps, vtt).ok_or_else(bad)?;
                counts.insert(lang, cues.len());
                files.push((format!("{lang}.{format}"), body))
            }
            if files.is_empty() {
                return Err(bad());
            }
            let mut out = Outcome::of(&json!({"result":counts,"warnings":warnings}))?;
            for (name, data) in files {
                out = out.with_file(
                    &name,
                    if vtt {
                        "text/vtt"
                    } else {
                        "application/x-subrip"
                    },
                    data.into_bytes(),
                )
            }
            return Ok(out);
        }

        if request.action != "encode" {
            return Err(PackError::invalid("unknown action"));
        }
        let Input { text } = input(request)?;
        let invalid = || PackError::invalid("invalid broadcast-captions input");
        Outcome::of(&json!({"result":lib::cea608_pairs(&text).ok_or_else(invalid)?}))
    }
}

fn parse(block: &str, vtt: bool) -> Option<serde_json::Value> {
    fn ms(s: &str) -> Option<u64> {
        let (t, f) = s.split_whitespace().next()?.rsplit_once(['.', ','])?;
        if f.len() != 3 {
            return None;
        }
        let mut parts = t.rsplit(':');
        let sec = parts.next()?.parse::<u64>().ok()?;
        let min = parts.next()?.parse::<u64>().ok()?;
        let hour = parts.next().unwrap_or("0").parse::<u32>().ok()?;
        if parts.next().is_some() || min >= 60 || sec >= 60 {
            return None;
        }
        Some(((u64::from(hour) * 60 + min) * 60 + sec) * 1000 + f.parse::<u64>().ok()?)
    }
    let mut lines = block.lines();
    let (a, b) = lines.find_map(|line| line.split_once("-->"))?;
    let start = ms(a)?;
    let end = ms(b)?;
    let mut text = lines
        .collect::<Vec<_>>()
        .join("\n")
        .replace("&lt;", "<")
        .replace("&gt;", ">");
    if vtt {
        text = text.replace("&amp;", "&")
    }
    (end > start && !text.trim().is_empty())
        .then(|| json!({"start_ms":start,"end_ms":end,"text":text}))
}
