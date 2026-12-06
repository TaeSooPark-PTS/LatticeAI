mod common;

use common::{loop_deps, loop_request, start_replay_worker};
use lattice_agent::kernel::agentloop::execution::{
    request_wants_computer_use, request_wants_knowledge, request_wants_web, url_named_in_request,
};
use lattice_agent::kernel::agentloop::Runtime;
use lattice_agent::kernel::policy::ToolPolicy;
use lattice_agent::kernel::state::{AgentRunContext, AgentState};
use lattice_agent::kernel::transcript::rag_grounding::{
    build_evidence_card, extract_evidence_passages, verify_grounded_answer, GroundingDefect,
};
use lattice_agent::kernel::transcript::{compact_transcript, distill_step_result};
use lattice_agent::prompts::signature;
use lattice_agent::seam::worker::WorkerClient;
use lattice_agent::tools::catalog::{coerce_and_unwrap_args, entry_for, native_entries};
use lattice_agent::tools::sandbox::Workspace;
use lattice_agent::{
    kernel::probe::cached, kernel::probe::measure, kernel::probe::store, kernel::probe::ProbeConfig,
};
use lattice_agent_parse::parse::action::extract_action_details;
use lattice_agent_parse::probe::{score_action, verdict_for, ActionScore};
use lattice_agent_parse::profile::{COMPACT, GUIDED, STANDARD};
use serde_json::{json, Map, Value};

fn scratch(name: &str) -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix(name)
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .expect("scratch dir")
}

#[tokio::test]
async fn probe_measures_reasoning_framing_and_grounding_with_legacy_cache_compatibility() {
    let dir_fixture = scratch("probe_measure");
    let dir = dir_fixture.path().to_path_buf();
    let config = ProbeConfig::new(dir.join("probe_cache"));

    std::fs::create_dir_all(&config.cache_dir).expect("cache dir");
    std::fs::write(
        config.cache_path(),
        r#"{"verdicts":{"13.3.1|legacy-model":{"profile":"compact","action":"repaired","menu_ok":true,"harness":"13.3.1"}}}"#,
    )
    .expect("write legacy cache");
    let legacy = cached(&config, "legacy-model", "13.3.1").expect("legacy hit");
    assert_eq!(legacy.profile, COMPACT);
    assert_eq!(legacy.action, ActionScore::Repaired);
    assert!(legacy.menu_ok);
    assert!(!legacy.reasoning_framed);
    assert!(!legacy.grounding_ok);

    let server = start_replay_worker(&dir).await;
    server.worker.push_completions(&[
        "<think>Need to write probe.txt</think>\n{\"thoughts\": \"write it\", \"action\": \"write_file\", \"args\": {\"path\": \"probe.txt\", \"content\": \"hello\\nshe said \\\"hi\\\"\\n\"}}".to_string(),
        "2".to_string(),
        "8443".to_string(),
    ]);
    let client = WorkerClient::new(&server.origin);
    let verdict = measure(&client, &config, Some("measured-model"), "13.3.1")
        .await
        .expect("measured verdict");
    assert_eq!(verdict.profile, COMPACT);
    assert!(verdict.menu_ok);
    assert!(verdict.reasoning_framed);
    assert!(verdict.grounding_ok);

    let detail = verdict.to_detail();
    assert_eq!(detail["reasoning_framed"], json!(true));
    assert_eq!(detail["grounding_ok"], json!(true));

    let cached_hit = cached(&config, "measured-model", "13.3.1").expect("cached hit");
    assert!(cached_hit.reasoning_framed);
    assert!(cached_hit.grounding_ok);
    assert_eq!(score_action(""), ActionScore::Failed);
    let stored = verdict_for(ActionScore::Clean, true);
    store(&config, "clean-model", "13.3.1", &stored);
    assert_eq!(
        cached(&config, "clean-model", "13.3.1")
            .expect("clean")
            .profile,
        STANDARD
    );
}

#[test]
fn parser_fallback_rungs_recover_unescaped_newlines_react_python_calls_and_xml_tags() {
    let raw_newline = "{\"thoughts\": \"line one\nline two\", \"action\": \"web_search\", \"args\": {\"query\": \"lattice\nrag\"}}";
    let (parsed, repairs) = extract_action_details(raw_newline).expect("unescaped_newline");
    assert_eq!(parsed["action"], json!("web_search"));
    assert_eq!(parsed["args"]["query"], json!("lattice\nrag"));
    assert!(
        repairs.contains(&"unescaped_newline".to_string()),
        "{repairs:?}"
    );
    assert!(
        !repairs.contains(&"truncated_close".to_string()),
        "{repairs:?}"
    );

    let react = "Thought: I should search the web.\nAction: web_search\nAction Input: {\"query\": \"LatticeAI 13\", \"max_results\": 5}";
    let (parsed_react, repairs_react) = extract_action_details(react).expect("react_format");
    assert_eq!(parsed_react["action"], json!("web_search"));
    assert_eq!(parsed_react["args"]["query"], json!("LatticeAI 13"));
    assert!(
        repairs_react.contains(&"react_format".to_string()),
        "{repairs_react:?}"
    );

    let react_tool = "Tool: computer_click\nInput: x=420, y=310, button=\"left\"";
    let (parsed_tool, repairs_tool) = extract_action_details(react_tool).expect("react Tool/Input");
    assert_eq!(parsed_tool["action"], json!("computer_click"));
    assert_eq!(parsed_tool["args"]["x"], json!(420));
    assert_eq!(parsed_tool["args"]["y"], json!(310));
    assert_eq!(parsed_tool["args"]["button"], json!("left"));
    assert!(
        repairs_tool.contains(&"react_format".to_string()),
        "{repairs_tool:?}"
    );

    for (input, expected_action, expected_check) in [
        (
            r#"web_fetch(url="https://example.com/docs")"#,
            "web_fetch",
            json!({"url": "https://example.com/docs"}),
        ),
        (
            r#"computer_click(x=420, y=310, button="left", double=False)"#,
            "computer_click",
            json!({"x": 420, "y": 310, "button": "left", "double": false}),
        ),
        (
            r#"knowledge_search(query='bitemporal graph', max_results=5, include_graph=True)"#,
            "knowledge_search",
            json!({"query": "bitemporal graph", "max_results": 5, "include_graph": true}),
        ),
    ] {
        let (parsed_py, repairs_py) = extract_action_details(input).expect("python_call");
        assert_eq!(parsed_py["action"], json!(expected_action));
        assert_eq!(parsed_py["args"], expected_check);
        assert!(
            repairs_py.contains(&"python_call".to_string()),
            "{repairs_py:?}"
        );
    }

    let xml = "<tool_call><name>computer_drag</name><x1>10</x1><y1>20</y1><x2>300</x2><y2>400</y2></tool_call>";
    let (parsed_xml, repairs_xml) = extract_action_details(xml).expect("xml_call");
    assert_eq!(parsed_xml["action"], json!("computer_drag"));
    assert_eq!(parsed_xml["args"]["x1"], json!("10"));
    assert_eq!(parsed_xml["args"]["y2"], json!("400"));
    assert!(repairs_xml.contains(&"xml_call".to_string()));
}

#[test]
fn catalog_coerces_and_unwraps_args_and_exposes_all_signatures() {
    let required_tools: Vec<String> = [
        "web_search",
        "web_fetch",
        "computer_ui_inspect",
        "computer_screenshot",
        "computer_status",
        "computer_click",
        "computer_type",
        "computer_key",
        "computer_scroll",
        "computer_move",
        "computer_drag",
        "computer_open_app",
        "computer_open_url",
        "knowledge_search",
        "knowledge_graph_search",
        "knowledge_graph_context",
        "knowledge_tree",
        "grep",
        "git_status",
        "git_diff",
    ]
    .into_iter()
    .map(String::from)
    .collect();

    let entries = native_entries(&required_tools);
    for tool in &required_tools {
        assert!(
            entry_for(&entries, tool).is_some(),
            "missing catalog entry for {tool}"
        );
    }
    assert_eq!(signature("web_search"), "web_search{query}");
    assert_eq!(signature("web_fetch"), "web_fetch{url}");
    assert_eq!(signature("computer_ui_inspect"), "computer_ui_inspect{app}");
    assert_eq!(signature("computer_click"), "computer_click{x, y}");
    assert_eq!(signature("computer_drag"), "computer_drag{x1, y1, x2, y2}");
    assert_eq!(
        signature("knowledge_graph_context"),
        "knowledge_graph_context{query}"
    );
    assert_eq!(signature("computer_screenshot"), "computer_screenshot");

    let click_entry = entry_for(&entries, "computer_click").expect("computer_click");
    let mut click_args: Map<String, Value> = serde_json::from_value(json!({
        "arguments": {
            "x": "420",
            "y": "310",
            "clicks": "2",
            "interval": "0.25",
            "double": "true"
        }
    }))
    .expect("map");
    let notes = coerce_and_unwrap_args(click_entry, &mut click_args);
    assert!(notes.contains(&"unwrapped:arguments".to_string()));
    assert_eq!(click_args["x"], json!(420));
    assert_eq!(click_args["y"], json!(310));
    assert_eq!(click_args["clicks"], json!(2));
    assert_eq!(click_args["interval"], json!(0.25));
    assert_eq!(click_args["double"], json!(true));

    let key_entry = entry_for(&entries, "computer_key").expect("computer_key");
    for (raw_key, expected_key) in [
        ("Enter", "return"),
        ("ESC", "escape"),
        ("cmd+s", "command+s"),
        ("Ctrl+Shift+P", "control+Shift+P"),
    ] {
        let mut kargs: Map<String, Value> =
            serde_json::from_value(json!({"key": raw_key})).expect("map");
        let knotes = coerce_and_unwrap_args(key_entry, &mut kargs);
        assert!(!knotes.is_empty(), "expected key alias note for {raw_key}");
        assert_eq!(kargs["key"], json!(expected_key));
    }
}

#[test]
fn bilingual_domain_classifiers_and_observation_first_ranking_work() {
    assert!(request_wants_web("Search the web for LatticeAI benchmarks"));
    assert!(request_wants_web("웹에서 최신 LatticeAI 릴리스를 검색해줘"));
    assert!(request_wants_web(
        "https://example.com/docs 페이지를 요약해줘"
    ));
    assert!(!request_wants_web(
        "워크스페이스에서 LatticeAI를 mcp.grep으로 검색해줘"
    ));

    assert!(request_wants_computer_use(
        "Click the Submit button on the screen"
    ));
    assert!(request_wants_computer_use(
        "화면에서 로그인 버튼을 클릭해줘"
    ));
    assert!(!request_wants_computer_use(
        "notes/hello.md 파일을 만들어줘"
    ));

    assert!(request_wants_knowledge(
        "Search the knowledge graph for entity resolution"
    ));
    assert!(request_wants_knowledge("지식 그래프에서 엔티티를 검색해줘"));
    assert!(!request_wants_knowledge("make a note"));

    assert_eq!(
        url_named_in_request("https://docs.lattice.ai/v13/guide를 web_fetch로 읽어줘").as_deref(),
        Some("https://docs.lattice.ai/v13/guide")
    );

    let dir_fixture = scratch("ranking_obs");
    let dir = dir_fixture.path().to_path_buf();
    let workspace = Workspace::new(dir.join("ws")).expect("workspace");
    let mut deps = lattice_agent::kernel::agentloop::LoopDeps::new(
        WorkerClient::new("http://127.0.0.1:9"),
        workspace,
    );
    deps.tool_names = vec![
        "computer_click".into(),
        "computer_type".into(),
        "computer_ui_inspect".into(),
        "computer_screenshot".into(),
        "write_file".into(),
        "read_file".into(),
    ];
    let runtime = Runtime::new(deps);
    let mut ctx = AgentRunContext::new();
    let request = "화면에서 확인 버튼을 클릭해줘";

    let ranked_before: Vec<String> = runtime
        .rank_catalog(&ctx, request)
        .into_iter()
        .map(|e| e.name)
        .collect();
    let pos_inspect = ranked_before
        .iter()
        .position(|n| n == "computer_ui_inspect")
        .expect("inspect");
    let pos_shot = ranked_before
        .iter()
        .position(|n| n == "computer_screenshot")
        .expect("screenshot");
    let pos_click = ranked_before
        .iter()
        .position(|n| n == "computer_click")
        .expect("click");
    assert!(pos_inspect < pos_click, "{ranked_before:?}");
    assert!(pos_shot < pos_click, "{ranked_before:?}");

    ctx.transcript.push(json!({
        "state": "EXECUTING",
        "action": "computer_ui_inspect",
        "args": {"app": "Finder"},
        "result": {"elements": [{"id": "btn_ok", "label": "확인", "x": 100, "y": 200, "width": 80, "height": 40}]}
    }));
    let ranked_after: Vec<String> = runtime
        .rank_catalog(&ctx, request)
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert_eq!(
        ranked_after.first().map(String::as_str),
        Some("computer_click"),
        "{ranked_after:?}"
    );
}

#[tokio::test]
async fn execution_resolves_ui_element_coords_fills_url_coerces_args_and_upgrades_refusal_hint() {
    let dir_fixture = scratch("exec_ui_url");
    let dir = dir_fixture.path().to_path_buf();
    let workspace = Workspace::new(dir.join("ws")).expect("workspace");
    let server = start_replay_worker(workspace.root()).await;
    server.worker.load_tool_calls(&[
        json!({
            "tool": "web_fetch",
            "result": {"url": "https://example.com/status", "content": "Service port is 8443."}
        }),
        json!({
            "tool": "computer_ui_inspect",
            "result": {
                "elements": [
                    {"id": "btn_submit", "label": "Submit", "bounds": {"x": 400, "y": 300, "width": 40, "height": 20}}
                ]
            }
        }),
        json!({
            "tool": "computer_click",
            "result": {"clicked": true, "x": 420, "y": 310}
        }),
    ]);
    server.worker.push_completions(&[
        r#"{"thoughts": "fetch page", "action": "web_fetch", "args": {}}"#.to_string(),
        r#"{"thoughts": "inspect ui", "action": "computer_ui_inspect", "args": {}}"#.to_string(),
        r#"{"thoughts": "click submit", "action": "computer_click", "args": {"arguments": {"element_id": "btn_submit", "clicks": "1"}}}"#.to_string(),
        r#"{"thoughts": "incomplete write", "action": "write_file", "args": {"path": "notes/out.md"}}"#.to_string(),
        r#"{"thoughts": "done", "action": "final", "message": "Service port is 8443."}"#.to_string(),
    ]);

    let mut deps = loop_deps(&server, workspace);
    for tool in ["web_fetch", "computer_ui_inspect", "computer_click", "grep"] {
        if !deps.tool_names.contains(&tool.to_string()) {
            deps.tool_names.push(tool.to_string());
        }
        deps.policies
            .tools
            .insert(tool.to_string(), ToolPolicy::read_only());
    }
    let mut runtime = Runtime::new(deps);
    let mut req = loop_request("https://example.com/status 확인하고 Submit 버튼을 클릭해줘");
    req.permission_mode = Some("bypass".into());

    let mut ctx = AgentRunContext::new();
    ctx.state = AgentState::Executing;
    runtime.execute(&mut ctx, &req).await.expect("execute");

    let calls = server.worker.observed_calls();
    assert_eq!(calls[0]["tool"], json!("web_fetch"));
    assert_eq!(calls[0]["args"]["url"], json!("https://example.com/status"));
    assert_eq!(calls[2]["tool"], json!("computer_click"));
    assert_eq!(calls[2]["args"]["x"], json!(420));
    assert_eq!(calls[2]["args"]["y"], json!(310));
    assert_eq!(calls[2]["args"]["clicks"], json!(1));

    assert!(ctx
        .trace
        .events
        .iter()
        .any(|e| e["decision"] == json!("request_arg_filled")));
    assert!(ctx
        .trace
        .events
        .iter()
        .any(|e| e["decision"] == json!("arg_coerced")));
    assert!(ctx
        .trace
        .events
        .iter()
        .any(|e| e["decision"] == json!("ui_element_resolved")));
    assert!(
        ctx.corrections.iter().any(|c| {
            let s = c.as_str().unwrap_or_default();
            s.contains("write_file{path, content}") && s.contains("the file's whole content")
        }),
        "correction must include tool signature and param hint: {:?}",
        ctx.corrections
    );
}

#[tokio::test]
async fn mid_run_adaptive_escalation_enables_json_prefix_then_demotes_to_guided_keeping_transcript()
{
    let dir_fixture = scratch("mid_run_escalation");
    let dir = dir_fixture.path().to_path_buf();
    let workspace = Workspace::new(dir.join("ws")).expect("workspace");
    let server = start_replay_worker(workspace.root()).await;

    let probe_cfg = ProbeConfig::new(dir.join("probe"));
    store(
        &probe_cfg,
        "flaky-model",
        lattice_agent::VERSION,
        &verdict_for(ActionScore::Clean, true),
    );

    server.worker.load_tool_calls(&[json!({
        "tool": "list_dir",
        "result": {"path": ".", "items": ["a.md", "b.md"], "count": 2}
    })]);
    server.worker.push_completions(&[
        r#"{"thoughts": "list dir", "action": "list_dir", "args": {"path": "."}}"#.to_string(),
        "not valid json 1".to_string(),
        "not valid json 2".to_string(),
        "not valid json 3".to_string(),
        "1".to_string(),
        "폴더에 파일이 2개 있습니다.".to_string(),
    ]);

    let mut deps = loop_deps(&server, workspace);
    deps.probe = Some(probe_cfg);
    deps.agent_profile = None;
    let mut runtime = Runtime::new(deps);
    let mut req = loop_request("이 폴더에 파일이 몇 개야?");
    req.executing_model = Some("flaky-model".into());

    let mut ctx = AgentRunContext::new();
    ctx.state = AgentState::Executing;
    runtime.execute(&mut ctx, &req).await.expect("execute");

    assert_eq!(ctx.state, AgentState::Verifying);
    assert!(
        ctx.trace
            .events
            .iter()
            .any(|e| e["decision"] == json!("adaptive_prefix_enabled")),
        "expected adaptive_prefix_enabled in trace: {:?}",
        ctx.trace.events
    );
    assert!(
        ctx.trace
            .events
            .iter()
            .any(|e| e["decision"] == json!("profile_demoted_mid_run")),
        "expected profile_demoted_mid_run in trace: {:?}",
        ctx.trace.events
    );
    assert!(ctx
        .transcript
        .iter()
        .any(|s| s["action"] == json!("list_dir") && s["result"]["count"] == json!(2)));
    assert!(ctx.final_message.contains('2'), "{}", ctx.final_message);
}

#[tokio::test]
async fn rag_grounding_distills_context_enforces_abstention_self_repairs_and_verifies_fail_closed()
{
    let shot = json!({
        "state": "EXECUTING",
        "action": "computer_screenshot",
        "result": {"ok": true, "screenshot_b64": "iVBORw0KGgoAAAANSUhEUg=="}
    });
    let ksearch = json!({
        "state": "EXECUTING",
        "action": "knowledge_search",
        "result": {
            "results": [
                {"path": "notes/old.md", "text": "Legacy port was 4040.", "is_superseded": true},
                {"path": "notes/active.md", "text": "Active port is 8443.", "is_superseded": false}
            ]
        }
    });
    let distilled = distill_step_result(&ksearch);
    assert_eq!(distilled["result"]["superseded_filtered"], json!(1));
    assert_eq!(distilled["result"]["results"].as_array().unwrap().len(), 1);
    let compacted = compact_transcript(&[shot, ksearch.clone()], 4, 700);
    assert_eq!(
        compacted[0]["result"]["screenshot_b64"],
        json!("[screenshot omitted: 24 bytes]")
    );

    let passages = extract_evidence_passages(&[ksearch]);
    assert_eq!(passages.len(), 2);
    let card = build_evidence_card(&passages, 1000);
    assert!(card.starts_with("[ACTIVE GROUNDED EVIDENCE]"));
    assert!(card.contains("8443"));
    assert!(card.contains("do not use"));

    let leak_report = verify_grounded_answer("The port is 4040 [1].", &passages);
    assert!(leak_report.has(GroundingDefect::SupersededFactLeak));

    let num_report = verify_grounded_answer("The port is 9999 [1].", &passages);
    assert!(num_report.has(GroundingDefect::NumericMismatch));

    let pol_report = verify_grounded_answer("Active port is not 8443 [1].", &passages);
    assert!(pol_report.has(GroundingDefect::PolarityMismatch));

    let dir_fixture = scratch("rag_abstention");
    let dir = dir_fixture.path().to_path_buf();
    let workspace = Workspace::new(dir.join("ws")).expect("workspace");
    let server = start_replay_worker(workspace.root()).await;
    server.worker.load_tool_calls(&[json!({
        "tool": "knowledge_search",
        "result": {
            "results": [
                {"path": "notes/old.md", "text": "Port was 4040.", "is_superseded": true}
            ]
        }
    })]);
    server.worker.push_completions(&[
        r#"{"thoughts": "search", "action": "knowledge_search", "args": {"query": "port"}}"#
            .to_string(),
        r#"{"thoughts": "hallucinate", "action": "final", "message": "포트를 4040으로 사용합니다."}"#
            .to_string(),
    ]);
    let mut deps = loop_deps(&server, workspace);
    deps.policies
        .tools
        .insert("knowledge_search".into(), ToolPolicy::read_only());
    let mut runtime = Runtime::new(deps);
    let req = loop_request("현재 서비스 포트 번호를 지식 베이스에서 찾아줘");
    let mut ctx = AgentRunContext::new();
    ctx.state = AgentState::Executing;
    runtime.execute(&mut ctx, &req).await.expect("execute");
    assert!(
        ctx.trace
            .events
            .iter()
            .any(|e| e["decision"] == json!("grounded_abstention_enforced")),
        "{:?}",
        ctx.trace.events
    );
    assert!(
        ctx.final_message.contains("찾을 수 없습니다"),
        "{}",
        ctx.final_message
    );

    let dir2_fixture = scratch("rag_self_repair");
    let dir2 = dir2_fixture.path().to_path_buf();
    let workspace2 = Workspace::new(dir2.join("ws")).expect("workspace");
    let server2 = start_replay_worker(workspace2.root()).await;
    server2.worker.load_tool_calls(&[json!({
        "tool": "knowledge_search",
        "result": {
            "results": [
                {"path": "notes/old.md", "text": "Service port is 4040.", "is_superseded": true},
                {"path": "notes/new.md", "text": "Service port is 8443.", "is_superseded": false}
            ]
        }
    })]);
    server2.worker.push_completions(&[
        r#"{"thoughts": "search", "action": "knowledge_search", "args": {"query": "port"}}"#
            .to_string(),
        r#"{"thoughts": "answer", "action": "final", "message": "Service port is 4040."}"#
            .to_string(),
        "Service port is 4040.".to_string(),
        r#"{"action": "verdict", "verdict": "PASS", "next_state": "DONE", "reason": "ok", "corrections": []}"#
            .to_string(),
    ]);
    let mut deps2 = loop_deps(&server2, workspace2);
    deps2
        .policies
        .tools
        .insert("knowledge_search".into(), ToolPolicy::read_only());
    let mut runtime2 = Runtime::new(deps2);
    let req2 = loop_request("What is the current service port?");
    let mut ctx2 = AgentRunContext::new();
    ctx2.state = AgentState::Executing;
    runtime2.execute(&mut ctx2, &req2).await.expect("execute");
    assert!(
        ctx2.trace
            .events
            .iter()
            .any(|e| e["decision"] == json!("grounded_answer_repaired")),
        "{:?}",
        ctx2.trace.events
    );
    runtime2.verify(&mut ctx2, &req2).await.expect("verify");
    assert_eq!(ctx2.state, AgentState::NeedsReview);
    assert!(
        ctx2.trace
            .events
            .iter()
            .any(|e| e["decision"] == json!("needs_review_rag_grounding")),
        "{:?}",
        ctx2.trace.events
    );

    let dir3_fixture = scratch("rag_guided_final");
    let dir3 = dir3_fixture.path().to_path_buf();
    let workspace3 = Workspace::new(dir3.join("ws")).expect("workspace");
    let server3 = start_replay_worker(workspace3.root()).await;
    server3
        .worker
        .push_completions(&["3".to_string(), "Service port is 8443 [1].".to_string()]);
    let mut deps3 = loop_deps(&server3, workspace3);
    deps3.agent_profile = Some(GUIDED);
    deps3.tool_names = vec!["write_file".into(), "read_file".into()];
    let mut runtime3 = Runtime::new(deps3);
    let req3 = loop_request("What is the service port?");
    let mut ctx3 = AgentRunContext::new();
    ctx3.state = AgentState::Executing;
    ctx3.transcript.push(json!({
        "state": "EXECUTING",
        "action": "web_fetch",
        "args": {"url": "https://example.com/port"},
        "result": {"url": "https://example.com/port", "content": "Service port is 8443."}
    }));
    runtime3
        .execute(&mut ctx3, &req3)
        .await
        .expect("guided execute");
    let prompts = server3.worker.observed_prompts();
    assert!(
        prompts
            .iter()
            .any(|p| p.contains("[ACTIVE GROUNDED EVIDENCE]") && p.contains("8443")),
        "guided final prompt must inject evidence card: {prompts:?}"
    );
    assert_eq!(ctx3.final_message, "Service port is 8443 [1].");
}
