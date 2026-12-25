use super::*;

fn step(action: &str, args: Value, results: Value) -> ObservedStep {
    ObservedStep {
        action: action.into(),
        args: args.as_object().cloned().unwrap_or_default(),
        results: result_texts(&results),
    }
}

/// "Copy the minutes of a month into the archive", as a run would record it.
fn copied(month: &str) -> ObservedRun {
    let text = format!("{month}월 회의에서 정한 내용입니다.");
    let source = format!("회의록_{month}월.txt");
    let target = format!("보관함/{month}월_회의록.md");
    ObservedRun {
        request: format!("회의록_{month}월.txt를 보관함에 정리해줘."),
        steps: vec![
            step(
                "read_file",
                json!({ "path": source }),
                json!({"path": source, "content": text}),
            ),
            step(
                "write_file",
                json!({"path": target, "content": format!("# 정리\n\n{text}\n")}),
                json!({ "path": target }),
            ),
        ],
        answer: format!("{month}월 회의록을 보관함에 정리했습니다."),
        llm_calls: 5,
    }
}

fn learned() -> Procedure {
    distill(&[copied("9"), copied("10"), copied("11")]).expect("three runs agree")
}

#[test]
fn three_runs_that_agree_become_one_procedure_with_a_parameter() {
    let procedure = learned();
    assert_eq!(procedure.pattern(), "회의록_{1}월.txt를 보관함에 정리해줘");
    assert_eq!(procedure.numeric, [true]);
    let steps = procedure.describe_steps();
    assert_eq!(steps[0]["args"]["path"], "회의록_{1}월.txt");
    assert_eq!(steps[1]["args"]["path"], "보관함/{1}월_회의록.md");
    assert_eq!(steps[1]["args"]["content"], "# 정리\n\n{#1.content}\n");

    let parameters = procedure
        .bind("회의록_12월.txt를  보관함에 정리해줘")
        .expect("same shape");
    assert_eq!(parameters, ["12"]);
    let read = BTreeMap::from([("content".to_string(), "12월에 정한 일".to_string())]);
    let args = procedure
        .args(1, &parameters, std::slice::from_ref(&read))
        .expect("args");
    assert_eq!(args["path"], "보관함/12월_회의록.md");
    assert_eq!(args["content"], "# 정리\n\n12월에 정한 일\n");
    assert_eq!(
        procedure.answer(&parameters, &[read]).as_deref(),
        Some("12월 회의록을 보관함에 정리했습니다.")
    );
    assert!(procedure.args(1, &parameters, &[]).is_none());
}

#[test]
fn a_request_of_another_shape_never_starts_it() {
    let procedure = learned();
    for request in [
        "회의록_12월.txt를 보관함에 정리해줘 그리고 원본은 삭제해줘",
        "회의록_12월.txt를 휴지통에 정리해줘",
        "회의록_12월.txt를 보관함에 정리하지마",
        "회의록_../../비밀월.txt를 보관함에 정리해줘",
        "회의록_십이월.txt를 보관함에 정리해줘",
        "회의록_월.txt를 보관함에 정리해줘",
        "",
    ] {
        assert!(procedure.bind(request).is_none(), "{request}");
    }
}

#[test]
fn names_are_separated_from_their_particles() {
    let greet = |name: &str, particle: &str| ObservedRun {
        request: format!("{name}{particle} 위한 환영 메모 만들어줘"),
        steps: vec![step(
            "write_file",
            json!({"path": format!("메모/{name}.md"), "content": format!("{name}님, 환영합니다.")}),
            json!({}),
        )],
        answer: "메모를 만들었습니다.".into(),
        llm_calls: 4,
    };
    let procedure = distill(&[
        greet("김민준", "을"),
        greet("박서희", "를"),
        greet("이도윤", "을"),
    ])
    .expect("procedure");
    assert_eq!(
        procedure.bind("최수아를 위한 환영 메모 만들어줘"),
        Some(vec!["최수아".to_string()])
    );
    let args = procedure.args(0, &["최수아".into()], &[]).expect("args");
    assert_eq!(args["content"], "최수아님, 환영합니다.");
}

#[test]
fn a_repeated_request_without_parameters_is_a_procedure_too() {
    let list = ObservedRun {
        request: "이번 주 할 일 목록 보여줘".into(),
        steps: vec![step("read_file", json!({"path": "할일.md"}), json!({}))],
        answer: "할 일 세 가지입니다.".into(),
        llm_calls: 4,
    };
    let runs = [list.clone(), list.clone(), list];
    let procedure = distill(&runs).expect("procedure");
    assert_eq!(procedure.bind("이번 주 할 일 목록 보여줘"), Some(vec![]));
    assert!(procedure.passes(&procedure.trials(&runs)));
}

#[test]
fn runs_that_a_model_had_to_think_about_are_not_distilled() {
    assert!(distill(&[copied("9"), copied("10")]).is_none(), "too few");
    let mut free = [copied("9"), copied("10"), copied("11")];
    free[1].steps[1].args["content"] = json!("모델이 새로 쓴 요약");
    assert!(distill(&free).is_none(), "written text differs");
    let mut order = [copied("9"), copied("10"), copied("11")];
    order[2].steps.reverse();
    assert!(distill(&order).is_none(), "another order");
    let mut asked = [copied("9"), copied("10"), copied("11")];
    asked[2].request = "11월 회의록 좀 옮겨줄래".into();
    assert!(distill(&asked).is_none(), "another request");
    let odd = |word: &str| ObservedRun {
        request: word.into(),
        ..copied("9")
    };
    assert!(distill(&[odd("가나"), odd("다라"), odd("마바")]).is_none());
}

#[test]
fn a_changed_procedure_fails_its_trials() {
    let runs = [copied("9"), copied("10"), copied("11")];
    let procedure = learned();
    let trials = procedure.trials(&runs);
    assert_eq!(trials.len(), 5);
    assert!(procedure.passes(&trials));
    assert!(!procedure.passes(&[]));
    assert!(
        !procedure.passes(&trials[3..]),
        "only refusals prove nothing"
    );
    let mut other = procedure.clone();
    other.steps[1].action = "local_write".into();
    assert!(!other.passes(&trials));
    let mut open = procedure;
    open.request[1] = RequestWord {
        before: String::new(),
        parameter: Some(0),
        after: vec![String::new()],
    };
    assert!(!open.passes(&trials));
}

fn finished(steps: Vec<Value>) -> AgentRunContext {
    let mut ctx = AgentRunContext::new();
    ctx.state = AgentState::Done;
    ctx.trace.llm_call("plan", None);
    ctx.final_message = "끝났습니다.".into();
    ctx.transcript = steps;
    ctx
}

#[test]
fn only_a_run_that_went_right_at_once_is_observed() {
    let read = json!({"state": "EXECUTING", "action": "read_file", "result": {"content": "가"},
        "args": {"path": "a.md", "workspace_id": "personal", "user_email": "a@b.c"}});
    let end = json!({"state": "EXECUTING", "action": "final"});
    let run = observe("보여줘 ", &finished(vec![read.clone(), end.clone()])).expect("clean run");
    assert_eq!(run.request, "보여줘");
    assert_eq!(run.llm_calls, 1);
    assert_eq!(run.steps.len(), 1);
    assert_eq!(run.steps[0].args.len(), 1, "scope arguments are not kept");

    let slip = json!({"state": "EXECUTING", "action": "read_file", "error": "없음"});
    let refused = json!({"state": "EXECUTING", "action": "write_file", "result": {"ok": false}});
    let skill = json!({"state": "EXECUTING", "action": "skill.a", "result": {"text": "x"}});
    for extra in [slip, refused, skill] {
        assert!(observe("a", &finished(vec![read.clone(), extra])).is_none());
    }
    assert!(observe("a", &finished(vec![end])).is_none(), "no tool ran");
    let mut retried = finished(vec![read.clone()]);
    retried.retry_count = 1;
    assert!(observe("a", &retried).is_none());
    let mut open = finished(vec![read.clone()]);
    open.state = AgentState::NeedsReview;
    assert!(observe("a", &open).is_none());
    let mut long = read;
    long["result"]["content"] = json!("가".repeat(MAX_TEXT_BYTES));
    assert!(observe("a", &finished(vec![long])).is_none());
}
