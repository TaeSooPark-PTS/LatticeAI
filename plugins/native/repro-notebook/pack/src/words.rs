//! Tells in the language of the user why a cell ran again.

use serde_json::{json, Value};

use crate::runner::Reason;

fn text(reason: &Reason, korean: bool) -> String {
    let name = reason.name.as_deref().unwrap_or_default();
    let (ko, en) = match reason.kind.as_str() {
        "code" => (
            "처음 실행하는 코드입니다".to_owned(),
            "this code has not run before".to_owned(),
        ),
        "file" => (
            format!("파일 `{name}`의 내용이 바뀌었습니다"),
            format!("the file `{name}` has changed"),
        ),
        "value" => (
            format!("`{name}`의 값이 바뀌었습니다"),
            format!("the value of `{name}` has changed"),
        ),
        "environment" => (
            "Python이나 설치된 패키지가 바뀌었습니다".to_owned(),
            "Python or an installed package has changed".to_owned(),
        ),
        "chance" => (
            "난수의 상태가 바뀌었습니다".to_owned(),
            "the state of the random numbers has changed".to_owned(),
        ),
        "unsteady" => (
            "저장할 수 없는 값이라 다시 만들었습니다".to_owned(),
            "its values cannot be kept, so they were made again".to_owned(),
        ),
        _ => (
            "앞의 셀이 남긴 설정이 바뀌었습니다".to_owned(),
            "a setting that earlier cells left has changed".to_owned(),
        ),
    };
    if korean {
        ko
    } else {
        en
    }
}

pub fn reasons(all: &[Reason], korean: bool) -> Value {
    all.iter()
        .map(|reason| json!({ "kind": reason.kind, "name": reason.name, "text": text(reason, korean) }))
        .collect()
}

pub fn notes(all: &[String], korean: bool) -> Vec<String> {
    all.iter()
        .map(|note| match (note.as_str(), korean) {
            ("packages", true) => "설치 명령은 실행하지 않았습니다. 필요한 패키지는 Python 환경에 미리 설치하세요".to_owned(),
            ("packages", false) => {
                "the command that installs packages did not run; install them into the Python environment first".to_owned()
            }
            (other, _) => other.to_owned(),
        })
        .collect()
}
