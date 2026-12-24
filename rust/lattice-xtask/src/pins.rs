use std::fs;
use std::path::Path;

use serde_json::Value;

const PIN: &str = "rust/lattice-backends/data/llama_server_pin.json";
const HELPER: &str = "rust/lattice-backends/src/runtime/llama_server/pin.rs";
const ENGINE: &str = "rust/lattice-engine/src/sys/mod.rs";
const ENGINE_BUILD: &str = "rust/lattice-engine/build.rs";
const DOCS: [&str; 6] = [
    "README.md",
    "README.ko.md",
    "FEATURE_STATUS.md",
    "docs/ko/FEATURE_STATUS.md",
    "docs/V16_0_0_PLAN.md",
    "docs/ko/V16_0_0_PLAN.md",
];

#[derive(Debug, PartialEq, Eq)]
struct Pin {
    build: u64,
    revision: String,
}

fn parse_pin(text: &str) -> Result<Pin, String> {
    let value: Value =
        serde_json::from_str(text).map_err(|error| format!("{PIN} is not JSON: {error}"))?;
    for (field, expected) in [
        ("schema", "lattice.llama-server.pin.v1"),
        ("repository", "https://github.com/ggml-org/llama.cpp.git"),
        ("manifest_schema", "lattice.llama-server.build.v1"),
    ] {
        if value[field] != expected {
            return Err(format!("{PIN}: `{field}` must be {expected:?}"));
        }
    }
    let build = value["build"]
        .as_u64()
        .filter(|build| *build > 0)
        .ok_or_else(|| format!("{PIN}: `build` must be a positive integer"))?;
    let revision = value["revision"]
        .as_str()
        .filter(|text| {
            text.len() == 40 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
        .ok_or_else(|| format!("{PIN}: `revision` must be a full lowercase commit id"))?;
    Ok(Pin {
        build,
        revision: revision.to_string(),
    })
}

fn number_after(text: &str, marker: &str) -> Vec<u64> {
    text.split(marker)
        .skip(1)
        .filter_map(|rest| {
            let digits: String = rest
                .trim_start_matches([' ', '`', ':', '='])
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            digits.parse().ok()
        })
        .collect()
}

fn source_problems(pin: &Pin, helper: &str, engine: &str, engine_build: &str) -> Vec<String> {
    let mut problems = Vec::new();
    if !helper.contains("include_str!(\"../../../data/llama_server_pin.json\")") {
        problems.push(format!("{HELPER} does not embed {PIN}"));
    }
    for (path, text, marker) in [
        (ENGINE, engine, "PINNED_LLAMA_BUILD: u32 ="),
        (ENGINE_BUILD, engine_build, "llama.cpp build "),
    ] {
        let builds = number_after(text, marker);
        if builds.is_empty() {
            problems.push(format!("{path} names no pinned build"));
        }
        for build in builds.into_iter().filter(|build| *build != pin.build) {
            problems.push(format!(
                "{path} names build {build}; the pin is {}",
                pin.build
            ));
        }
    }
    problems
}

fn doc_builds(text: &str) -> Vec<u64> {
    let mut builds: Vec<u64> = text
        .lines()
        .filter(|line| line.contains("llama.cpp"))
        .flat_map(|line| [number_after(line, "build "), number_after(line, "빌드 ")])
        .flatten()
        .filter(|build| *build >= 1000)
        .collect();
    builds.sort_unstable();
    builds.dedup();
    builds
}

fn doc_commits(text: &str) -> Vec<String> {
    text.lines()
        .filter(|line| line.contains("llama.cpp"))
        .flat_map(|line| ["commit `", "커밋 `"].map(|marker| line.split(marker).skip(1)))
        .flatten()
        .map(|rest| rest.chars().take_while(char::is_ascii_hexdigit).collect())
        .filter(|commit: &String| commit.len() >= 7)
        .collect()
}

fn doc_problems(pin: &Pin, path: &str, text: &str) -> Vec<String> {
    let builds = doc_builds(text);
    if builds.is_empty() {
        return vec![format!("{path} names no pinned build")];
    }
    let drifted = builds
        .into_iter()
        .filter(|build| *build != pin.build)
        .map(|build| format!("{path} names build {build}; the pin is {}", pin.build));
    let commits = doc_commits(text)
        .into_iter()
        .filter(|commit| !pin.revision.starts_with(commit.as_str()))
        .map(|commit| format!("{path} names commit {commit}; the pin is {}", pin.revision));
    drifted.chain(commits).collect()
}

fn check(read: impl Fn(&str) -> Result<String, String>) -> Result<Pin, String> {
    let pin = parse_pin(&read(PIN)?)?;
    let mut problems = source_problems(&pin, &read(HELPER)?, &read(ENGINE)?, &read(ENGINE_BUILD)?);
    for path in DOCS {
        match read(path) {
            Ok(text) => problems.extend(doc_problems(&pin, path, &text)),
            Err(error) => problems.push(error),
        }
    }
    if problems.is_empty() {
        Ok(pin)
    } else {
        Err(format!("engine pin mismatch:\n  {}", problems.join("\n  ")))
    }
}

pub fn run(root: &Path) -> Result<(), String> {
    let pin = check(|path| {
        fs::read_to_string(root.join(path)).map_err(|error| format!("cannot read {path}: {error}"))
    })?;
    println!(
        "pin-check: ok (build {}, revision {}, {} documents)",
        pin.build,
        pin.revision,
        DOCS.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const REVISION: &str = "1579b02545274244eb159d204218d8dfab37baf0";

    fn json(build: &str, revision: &str) -> String {
        format!(
            r#"{{"schema":"lattice.llama-server.pin.v1","repository":"https://github.com/ggml-org/llama.cpp.git","revision":"{revision}","build":{build},"manifest_schema":"lattice.llama-server.build.v1"}}"#
        )
    }

    #[test]
    fn a_pin_needs_a_build_number_and_a_full_commit() {
        assert_eq!(parse_pin(&json("12977", REVISION)).unwrap().build, 12977);
        assert!(parse_pin(&json("0", REVISION)).is_err());
        assert!(parse_pin(&json("\"12977\"", REVISION)).is_err());
        assert!(parse_pin(&json("12977", "1579b0254")).is_err());
        assert!(parse_pin(&json("12977", &REVISION.to_uppercase())).is_err());
        assert!(parse_pin("{}").is_err());
    }

    #[test]
    fn a_source_that_drifts_from_the_pin_is_reported() {
        let pin = parse_pin(&json("12977", REVISION)).unwrap();
        let helper = "include_str!(\"../../../data/llama_server_pin.json\")";
        let engine = "pub const PINNED_LLAMA_BUILD: u32 = 12977;";
        let build = "\"llama.cpp build 12977 not found\"";
        assert!(source_problems(&pin, helper, engine, build).is_empty());
        for (helper, engine, build) in [
            ("", engine, build),
            (helper, "pub const PINNED_LLAMA_BUILD: u32 = 13368;", build),
            (helper, "", build),
            (helper, engine, "\"llama.cpp build 13368 not found\""),
        ] {
            assert_eq!(source_problems(&pin, helper, engine, build).len(), 1);
        }
    }

    #[test]
    fn documents_are_read_in_both_languages() {
        assert_eq!(doc_builds("**`llama.cpp 1.2.0` (`build 13368`)**"), [13368]);
        assert_eq!(doc_builds("`llama.cpp` 1.1.1(빌드 `12977`)"), [12977]);
        assert!(doc_builds("build 13368 of something else").is_empty());
    }

    #[test]
    fn a_document_that_drifts_from_the_pin_is_reported() {
        let pin = parse_pin(&json("12977", REVISION)).unwrap();
        let problems = |text| doc_problems(&pin, "README.md", text).len();
        assert_eq!(
            problems("`llama.cpp` 1.1.1 (`build 12977`, commit `1579b0254`)"),
            0
        );
        assert_eq!(problems("`llama.cpp` 1.2.0 (`build 13368`)"), 1);
        assert_eq!(problems("`llama.cpp`(빌드 12977, 커밋 `7b923e60a`)"), 1);
        assert_eq!(problems("no engine here"), 1);
    }

    #[test]
    fn drifted_and_missing_documents_fail_the_check() {
        let with_last_document = |last: Option<&'static str>| {
            check(move |path| match path {
                PIN => Ok(json("12977", REVISION)),
                HELPER => Ok("include_str!(\"../../../data/llama_server_pin.json\")".into()),
                ENGINE => Ok("pub const PINNED_LLAMA_BUILD: u32 = 12977;".into()),
                ENGINE_BUILD => Ok("\"llama.cpp build 12977 not found\"".into()),
                path if path == DOCS[5] => last
                    .map(str::to_string)
                    .ok_or_else(|| format!("cannot read {path}")),
                _ => Ok("`llama.cpp` (`build 12977`)".into()),
            })
        };
        assert!(with_last_document(Some("`llama.cpp` (`build 12977`)")).is_ok());
        for last in [Some("`llama.cpp` (`build 13368`)"), None] {
            assert!(with_last_document(last).unwrap_err().contains(DOCS[5]));
        }
    }
}
