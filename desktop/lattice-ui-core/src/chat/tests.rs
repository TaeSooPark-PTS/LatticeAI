use super::*;
use crate::sse::Reader;

fn said(stream: &str) -> Vec<Piece> {
    read(&Reader::default().push(stream.as_bytes()).unwrap())
}

const PLAN: &str = r#"{"chunk":"계획","agent":{"status":"awaiting_approval","run_id":"r1",
    "approval":{"token":"secret-1","plan_summary":"파일을 만듭니다"},
    "plan":{"steps":[{"action":"write_file","args":{"path":"a.md","content":"long"}},{"x":1}]}}}"#;

fn plan() -> String {
    format!("data: {}\n\n", PLAN.replace('\n', " "))
}

#[test]
fn an_answer_is_read_as_web_studio_reads_it() {
    let words = |text: &str| Piece::Words(text.to_owned());
    assert_eq!(
        said(
            "data: {\"type\":\"retrieval_edges\",\"text\":\"x\"}\n\n\
             data: {\"chunk\":\"안\"}\n\ndata: {\"chunk\":\"녕\"}\n\n\
             event: agent_step\ndata: {\"chunk\":\"x\"}\n\n\
             data: {\"chunk\":\"\",\"trace_id\":1}\n\ndata: [DONE]\n\ndata: {\"chunk\":\"late\"}\n\n"
        ),
        [words("안녕"), Piece::Done]
    );
    assert_eq!(
        said("data: {\"chunk\":\"half\",\"error\":\"model stopped\"}\n\n"),
        [words("half"), Piece::Trouble("model stopped".into())]
    );
    assert_eq!(
        said("event: hybrid_done\ndata: {\"answer\":\"all\"}\n\n"),
        [Piece::Whole("all".into())]
    );
    assert_eq!(said("data: not json\n\n"), []);
}

#[test]
fn a_plan_is_shown_without_its_token() {
    let pieces = said(&plan());
    let [Piece::Words(_), Piece::Approval(approval)] = &pieces[..] else {
        panic!("{pieces:?}");
    };
    assert_eq!(approval.steps, ["write_file content=… path=a.md"]);
    assert_eq!(approval.summary, "파일을 만듭니다");
    assert!(!format!("{pieces:?}").contains("secret-1"));
}

#[test]
fn an_answer_grows_until_it_ends() {
    let mut talk = Talk::default();
    let first = talk.begin("질문", false);
    assert_eq!(first["stream"], true);
    assert!(talk.is_answering());
    talk.hear(vec![Piece::Words("답".into())]);
    talk.hear(vec![Piece::Words("변".into())]);
    assert_eq!(talk.last_answer(), Some("답변"));
    talk.hear(vec![Piece::Trouble("host".into())]);
    talk.end(Some("here".into()));
    talk.hear(vec![Piece::Words("late".into())]);
    let last = talk.turns.last().unwrap();
    assert_eq!(
        (last.text.as_str(), last.trouble.as_deref()),
        ("답변", Some("host"))
    );
    assert_eq!(talk.last_answer(), None);
    let second = talk.begin("또", true);
    assert_eq!(second["conversation_id"], first["conversation_id"]);
    assert_eq!(second["source"], "voice");
}

#[test]
fn a_plan_is_decided_once() {
    let mut talk = Talk::default();
    let _ = talk.begin("만들어 줘", false);
    talk.hear(said(&plan()));
    talk.end(None);
    assert!(talk.decide(0).is_none());
    assert!(talk.decide(1).is_some());
    assert!(talk.decide(1).is_none(), "the answer is on its way");
    talk.decided(1, Err(Some("needs a key".into())));
    assert!(talk.decide(1).is_some(), "the person may try again");
    talk.decided(
        1,
        Ok(Resumed::Finished {
            text: Some("만들었습니다".into()),
            next: None,
        }),
    );
    assert!(talk.decide(1).is_none());
    let turn = &talk.turns[1];
    assert_eq!(turn.text, "만들었습니다");
    assert_eq!(turn.trouble, None);
    assert_eq!(turn.approval.as_ref().unwrap().decision, Decision::Approved);
}
