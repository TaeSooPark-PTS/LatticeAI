//! Writes copies of reports that are text.

use lattice_pack_sdk::{PackError, PackResult};
use pack_mask::Masker;
use serde_json::{Map, Value};

use super::Copy;

/// Parts of a report of macOS that tell about the crash and not about the computer or its owner.
const ABOUT: &[&str] = &[
    "app_name",
    "app_version",
    "build_version",
    "bug_type",
    "bundleID",
    "is_first_party",
    "name",
    "os_version",
    "platform",
    "timestamp",
];
const REPORT: &[&str] = &[
    "asi",
    "bug_type",
    "bundleInfo",
    "captureTime",
    "cpuType",
    "exception",
    "faultingThread",
    "legacyInfo",
    "modelCode",
    "osVersion",
    "procName",
    "procPath",
    "procRole",
    "sharedCache",
    "termination",
    "threads",
    "translated",
    "usedImages",
    "version",
];
const THREAD: &[&str] = &["frames", "id", "name", "queue", "triggered"];

fn only(value: &mut Value, names: &[&str]) {
    if let Value::Object(fields) = value {
        fields.retain(|name, _| names.contains(&name.as_str()));
    }
}

fn hide(value: &mut Value, masker: &mut Masker) {
    match value {
        Value::String(text) => *text = masker.text(text),
        Value::Array(values) => values.iter_mut().for_each(|value| hide(value, masker)),
        Value::Object(fields) => {
            let old = std::mem::take(fields);
            *fields = old
                .into_iter()
                .map(|(name, mut value)| {
                    match &mut value {
                        Value::String(text) if name != "uuid" => *text = masker.named(&name, text),
                        Value::String(_) => {}
                        other => hide(other, masker),
                    }
                    (name, value)
                })
                .collect::<Map<_, _>>();
        }
        _ => {}
    }
}

pub fn ips(report: &str, masker: &mut Masker) -> PackResult<Copy> {
    let broken = || PackError::invalid("the crash report is not complete").at("/crash");
    let (about, body) = match report.split_once('\n') {
        Some((about, body)) if serde_json::from_str::<Value>(about).is_ok() => (Some(about), body),
        _ => (None, report),
    };
    let mut bytes = Vec::new();
    if let Some(about) = about {
        let mut about: Value = serde_json::from_str(about).map_err(|_| broken())?;
        only(&mut about, ABOUT);
        hide(&mut about, masker);
        bytes.extend(about.to_string().into_bytes());
        bytes.push(b'\n');
    }
    let mut body: Value = serde_json::from_str(body).map_err(|_| broken())?;
    only(&mut body, REPORT);
    if let Some(Value::Array(threads)) = body.get_mut("threads") {
        threads.iter_mut().for_each(|thread| only(thread, THREAD));
    }
    hide(&mut body, masker);
    bytes.extend(serde_json::to_vec_pretty(&body).map_err(|_| broken())?);
    bytes.push(b'\n');
    Ok(Copy {
        bytes,
        kept: vec!["threads", "stacks", "places in code", "libraries", "reason"],
        removed: vec![
            "numbers of the device and the user",
            "values in registers",
            "other programs",
        ],
    })
}

pub fn crash(report: &str, masker: &mut Masker) -> Copy {
    const PRIVATE: [&str; 9] = [
        "Anonymous UUID",
        "CrashReporter Key",
        "Incident Identifier",
        "User ID",
        "Parent Process",
        "Responsible",
        "Coalition",
        "Sleep/Wake UUID",
        "Bridge OS",
    ];
    let mut lines = Vec::new();
    let mut skips = false;
    for line in report.lines() {
        let starts = |names: &[&str]| names.iter().any(|name| line.starts_with(name));
        let state = line.contains("Thread State") || line.contains("crashed with");
        if state
            || starts(&[
                "VM Region",
                "External Modification",
                "Logical CPU",
                "Instruction Stream",
            ])
        {
            skips = true;
        } else if starts(&["Binary Images:", "Thread "]) {
            skips = false;
        }
        if !skips && !starts(&PRIVATE) {
            lines.push(line);
        }
    }
    let mut text = masker.text(&lines.join("\n"));
    text.push('\n');
    Copy {
        bytes: text.into_bytes(),
        kept: vec!["threads", "stacks", "places in code", "libraries", "reason"],
        removed: vec![
            "numbers of the device and the user",
            "values in registers",
            "other programs",
        ],
    }
}

pub fn log(text: &str, masker: &mut Masker) -> Copy {
    Copy {
        bytes: masker.text(text).into_bytes(),
        kept: vec!["text"],
        removed: vec!["secrets and personal data"],
    }
}
