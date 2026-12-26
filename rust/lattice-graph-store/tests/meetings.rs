use lattice_graph_store::graph_write::meetings::MeetingSegment;
use lattice_graph_store::graph_write::spatial::Partition;
use lattice_graph_store::graph_write::GraphWriter;

fn segment(source: &str, start_ms: u64, text: &str) -> MeetingSegment {
    MeetingSegment {
        key: format!("k{start_ms}"),
        source: source.into(),
        start_ms,
        end_ms: start_ms + 900,
        text: text.into(),
    }
}

#[test]
fn a_meeting_is_kept_for_its_owner_and_taken_up_again() {
    let folder = tempfile::tempdir().expect("folder");
    let store =
        lattice_base::store::Store::open(&folder.path().join("brain.sqlite")).expect("store");
    let writer =
        GraphWriter::open(std::sync::Arc::new(store), folder.path().join("blobs")).expect("writer");
    let mine = Partition {
        owner: "kim".into(),
        workspace: "w1".into(),
    };
    let other = Partition {
        owner: "lee".into(),
        workspace: "w1".into(),
    };
    writer
        .begin_meeting(&mine, "m1", "주간 회의", "2026-12-25T10:00:00+09:00")
        .expect("begin");
    writer
        .save_meeting_segment(&mine, "m1", &segment("system", 1_000, "네"))
        .expect("save");
    writer
        .save_meeting_segment(&mine, "m1", &segment("microphone", 0, "안녕하세요"))
        .expect("save");
    assert!(writer
        .save_meeting_segment(&other, "m1", &segment("microphone", 0, "x"))
        .is_err());
    assert!(writer.meetings(&other).expect("list").is_empty());
    assert!(writer.close_meeting(&mine, "m1", None).expect("close"));

    writer
        .begin_meeting(&mine, "m1", "다른 제목", "2027-01-01T00:00:00+09:00")
        .expect("again");
    let meeting = writer.meeting(&mine, "m1").expect("read").expect("there");
    assert_eq!((meeting.title.as_str(), meeting.segments), ("주간 회의", 2));
    assert!(!meeting.ended && meeting.started_at.starts_with("2026"));
    let words = writer.meeting_segments(&mine, "m1").expect("words");
    assert_eq!(words[0].text, "안녕하세요");

    writer
        .close_meeting(&mine, "m1", Some("source:1"))
        .expect("close");
    writer.close_meeting(&mine, "m1", None).expect("close");
    let meeting = writer.meeting(&mine, "m1").expect("read").expect("there");
    assert_eq!(meeting.source_node.as_deref(), Some("source:1"));
    assert!(!writer.delete_meeting(&other, "m1").expect("not theirs"));
    assert!(writer.delete_meeting(&mine, "m1").expect("delete"));
    assert!(writer
        .meeting_segments(&mine, "m1")
        .expect("words")
        .is_empty());
    for (id, title) in [("a.b", "x"), ("m2", " ")] {
        assert!(writer.begin_meeting(&mine, id, title, "").is_err());
    }
}
