use super::*;
use lattice_auth::{AuthConfig, AuthState};
use std::path::PathBuf;

struct Place {
    _dir: tempfile::TempDir,
    data: PathBuf,
    root: PathBuf,
}

fn place() -> Place {
    let dir = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(dir.path()).unwrap();
    let (data, root) = (base.join("data"), base.join("work"));
    std::fs::create_dir_all(&root).unwrap();
    Place {
        _dir: dir,
        data,
        root,
    }
}

fn book(place: &Place) -> ActionRecoveryLedger {
    let auth = AuthState::new(AuthConfig {
        data_dir: place.data.clone(),
        ..AuthConfig::default()
    });
    ActionRecoveryLedger::new(GovernanceState::open(auth, &place.data, &place.root, None))
}

fn journal(book: &ActionRecoveryLedger, place: &Place) -> Arc<dyn RunJournal> {
    book.open(RunIdentity {
        user_email: Some("kim@lattice.test".into()),
        workspace_id: None,
        request: "주간 보고서를 정리해줘".into(),
        root: place.root.clone(),
    })
}

fn put(journal: &dyn RunJournal, path: &Path, text: &str) -> Result<bool, ToolError> {
    journal.write(path, text.as_bytes(), &mut || {
        std::fs::write(path, text).map_err(|error| ToolError::tool(error.to_string()))?;
        Ok(true)
    })
}

fn runs(book: &ActionRecoveryLedger) -> Vec<Value> {
    let owner = Owner::new(Some("kim@lattice.test"), None);
    let listed = listed(&book.open_ledger().unwrap(), &owner).unwrap();
    listed["runs"].as_array().unwrap().clone()
}

#[test]
fn an_action_on_the_desktop_is_noted_and_left_to_the_person() {
    let place = place();
    let book = book(&place);
    let journal = journal(&book, &place);
    let ui = json!({"app": "com.apple.mail", "title": "받은 편지함"});
    let note = ActionNote {
        tool: "computer_click".into(),
        tier: "A4",
        ui: Some(ui.clone()),
    };
    journal.begin(&note).unwrap();
    journal.end(true, Some(ui));
    let path = place.root.join("a.md");
    put(journal.as_ref(), &path, "글").unwrap();
    let report = journal.undo(UndoReason::Cancelled);
    assert_eq!(report.restored, ["a.md"]);
    assert_eq!(report.outside, ["computer_click"]);
    assert!(!path.exists());
    let run = runs(&book).remove(0);
    assert_eq!(run["state"], NEEDS_REVIEW);
    assert_eq!(
        run["outside"],
        json!([{"tool": "computer_click", "tier": "A4", "app": "com.apple.mail",
                "window": "받은 편지함"}])
    );
}

#[test]
fn nothing_is_written_after_the_run_was_taken_back() {
    let place = place();
    let book = book(&place);
    let journal = journal(&book, &place);
    let path = place.root.join("a.md");
    put(journal.as_ref(), &path, "하나").unwrap();
    journal.undo(UndoReason::Cancelled);
    assert!(put(journal.as_ref(), &path, "늦은 글").is_err());
    assert!(!path.exists());
}

#[test]
fn a_write_that_breaks_off_is_repaired_at_once() {
    let place = place();
    let book = book(&place);
    let journal = journal(&book, &place);
    let path = place.root.join("a.md");
    std::fs::write(&path, "원본").unwrap();
    let broken = journal.write(&path, "새로운 긴 글".as_bytes(), &mut || {
        std::fs::write(&path, "새로").unwrap();
        Err(ToolError::tool("the disk is full"))
    });
    assert_eq!(broken.unwrap_err().message, "the disk is full");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "원본");
    journal.keep();
    assert!(runs(&book).is_empty(), "nothing changed in the end");
}

#[test]
fn a_file_whose_earlier_state_cannot_be_kept_is_not_written() {
    let place = place();
    let book = book(&place);
    let journal = journal(&book, &place);
    let path = place.root.join("big.bin");
    let file = File::create(&path).unwrap();
    file.set_len(files::KEEP_MAX_BYTES + 1).unwrap();
    assert!(put(journal.as_ref(), &path, "x").is_err());
    assert_eq!(
        std::fs::metadata(&path).unwrap().len(),
        files::KEEP_MAX_BYTES + 1
    );
}

#[test]
fn a_second_application_leaves_the_runs_of_the_first_alone() {
    let place = place();
    let first = book(&place);
    let journal = journal(&first, &place);
    let path = place.root.join("a.md");
    put(journal.as_ref(), &path, "하는 중").unwrap();
    assert_eq!(book(&place).recover_interrupted().unwrap(), 0);
    assert!(path.exists());
    drop((first, journal));
    assert_eq!(book(&place).recover_interrupted().unwrap(), 1);
    assert!(!path.exists());
}

#[test]
fn the_request_is_kept_without_secrets() {
    let place = place();
    let book = book(&place);
    let journal = book.open(RunIdentity {
        user_email: Some("kim@lattice.test".into()),
        request: "010-1234-5678 번호를 메모에 적어줘".into(),
        root: place.root.clone(),
        ..RunIdentity::default()
    });
    put(journal.as_ref(), &place.root.join("a.md"), "메모").unwrap();
    journal.keep();
    let run = runs(&book).remove(0);
    assert!(!run["request"].as_str().unwrap().contains("1234-5678"));
}

#[test]
fn a_run_that_is_going_on_when_its_owner_is_deleted_still_puts_its_files_back() {
    use crate::governance::erasure::{erase, Gone};
    let place = place();
    let book = book(&place);
    let path = place.root.join("a.md");
    for finishes in [false, true] {
        std::fs::write(&path, "원본").unwrap();
        let journal = journal(&book, &place);
        put(journal.as_ref(), &path, "바뀐 글").unwrap();
        erase(&book.governance, Gone::Person("KIM@lattice.test")).unwrap();
        if finishes {
            journal.keep();
        } else {
            assert_eq!(journal.undo(UndoReason::Failed).restored, ["a.md"]);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "원본");
        }
        assert!(runs(&book).is_empty(), "its copies are gone");
        assert!(book.open_ledger().unwrap().running().unwrap().is_empty());
    }
}
