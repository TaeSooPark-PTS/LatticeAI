use std::collections::BTreeMap;

use lattice_base::store::{open_read_only, open_read_write};
use lattice_vault::{files, registry};

use super::place as placing;
use super::*;

const TEXT: &str = "the plan for the harbour house";

struct Home {
    folder: tempfile::TempDir,
    code: String,
}

impl Home {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("data");
        std::fs::create_dir(&root).unwrap();
        std::env::set_var(lattice_vault::device::KEYSTORE_ENV, "software");
        let made = Vault::create(&root, "now").unwrap();
        registry::publish(&Arc::new(made.vault));
        Self {
            folder,
            code: made.recovery_code.to_string(),
        }
    }

    fn root(&self) -> PathBuf {
        self.folder.path().join("data")
    }

    fn backups(&self) -> PathBuf {
        self.folder.path().join("backups")
    }

    fn vault(&self) -> Arc<Vault> {
        vault_at(&self.root()).unwrap()
    }

    fn open(&self) -> Capsule {
        Capsule::open(&self.backups(), &self.vault(), "now").unwrap()
    }

    /// A small data folder with one of each kind of file.
    fn fill(&self) {
        let root = self.root();
        let graph = open_read_write(&root.join("knowledge_graph.sqlite")).unwrap();
        graph
            .execute_batch(
                "PRAGMA journal_mode=WAL;
                 CREATE TABLE kg_meta(key TEXT PRIMARY KEY, value TEXT);
                 CREATE TABLE note(id INTEGER PRIMARY KEY, text TEXT);
                 WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<20000)
                 INSERT INTO note(text) SELECT printf('note %08d %s', i, hex(randomblob(24))) FROM n;",
            )
            .unwrap();
        graph
            .execute("UPDATE note SET text=?1 WHERE id=1", [TEXT])
            .unwrap();
        lattice_graph_store::regenerate_lineage(&graph).unwrap();
        for name in [
            "audit_events.sqlite",
            "cag.sqlite",
            "packs/lab/records.sqlite3",
        ] {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            open_read_write(&path)
                .unwrap()
                .execute_batch("CREATE TABLE one(v); INSERT INTO one VALUES('first');")
                .unwrap();
        }
        for folder in ["knowledge_graph_blobs/ab", "ann", "rust_agent_runs"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        files::write(root.join("knowledge_graph_blobs/ab/film"), film()).unwrap();
        files::write(root.join("ann/index"), "vectors").unwrap();
        files::write(root.join("users.json"), "[\"mina\"]").unwrap();
        files::write(root.join("sessions.json"), "{}").unwrap();
        let runs = root.join("rust_agent_runs/one.jsonl");
        std::fs::write(
            &runs,
            &*files::lines_to_store(&runs, "{\"a\":1}\n").unwrap(),
        )
        .unwrap();
    }

    fn take(&self, capsule: &mut Capsule, unix: i64, kind: Kind) -> Summary {
        let taken = Taken {
            kind,
            note: "",
            at: "then",
            unix,
        };
        capsule.take(&self.root(), &taken, &mut |_| true).unwrap()
    }

    fn text(&self, id: i64) -> Option<String> {
        open_read_only(&self.root().join("knowledge_graph.sqlite"))
            .unwrap()
            .query_row("SELECT text FROM note WHERE id=?1", [id], |row| row.get(0))
            .ok()
    }

    fn lineage(&self) -> [u8; 16] {
        let graph = open_read_only(&self.root().join("knowledge_graph.sqlite")).unwrap();
        let text: String = graph
            .query_row("SELECT value FROM kg_meta", [], |row| row.get(0))
            .unwrap();
        u128::from_str_radix(&text, 16).unwrap().to_be_bytes()
    }

    /// Everything that a backup covers, as its content.
    fn content(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        let (stores, others) = snapshot::covered(&self.root()).unwrap();
        let mut all = BTreeMap::new();
        for store in stores {
            let conn = open_read_only(&self.root().join(&store)).unwrap();
            let table = if store.ends_with("knowledge_graph.sqlite") {
                "note"
            } else {
                "one"
            };
            let rows: String = conn
                .query_row(
                    &format!("SELECT group_concat(quote(t.rowid)||quote(t.x)) FROM (SELECT rowid,* FROM {table}) t")
                        .replace("t.x", if table == "note" { "t.text" } else { "t.v" }),
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            all.insert(store, rows.into_bytes());
        }
        for file in others {
            let bytes = files::read(self.root().join(&file)).unwrap();
            all.insert(file, bytes);
        }
        all
    }
}

/// Bytes that do not repeat, so that only equal content can be stored once.
fn film() -> Vec<u8> {
    let key = Key::random().unwrap();
    let mut film = Vec::new();
    let mut last = [0u8; 32];
    for part in 0..60_000u32 {
        let mut mac = packs::name_of(&key, &[&last[..], &part.to_le_bytes()].concat()).unwrap();
        std::mem::swap(&mut last, &mut mac);
        film.extend_from_slice(&last);
    }
    film
}

fn packs_of(folder: &Path) -> Vec<PathBuf> {
    let mut packs: Vec<PathBuf> = std::fs::read_dir(folder.join(PACKS))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    packs.sort();
    packs
}

#[test]
fn a_second_backup_stores_only_what_changed_and_nothing_readable() {
    let home = Home::new();
    home.fill();
    let mut capsule = home.open();
    let first = home.take(&mut capsule, 1, Kind::Manual);
    assert!(first.new_bytes * 10 > first.bytes * 9, "{first:?}");
    let same = home.take(&mut capsule, 2, Kind::Manual);
    assert!(same.new_bytes < 1024, "{same:?}");

    let graph = open_read_write(&home.root().join("knowledge_graph.sqlite")).unwrap();
    graph
        .execute("UPDATE note SET text='another' WHERE id=700", [])
        .unwrap();
    let mut longer = films_with_a_start(&home);
    files::write(home.root().join("knowledge_graph_blobs/ab/film"), &longer).unwrap();
    longer.clear();
    let edited = home.take(&mut capsule, 3, Kind::Manual);
    assert!(edited.new_bytes < 1024 * 1024, "{edited:?}");
    assert!(edited.new_bytes * 5 < edited.bytes, "{edited:?}");

    let mut waiting = vec![home.backups()];
    while let Some(folder) = waiting.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                waiting.push(path);
                continue;
            }
            if path.file_name().is_some_and(|name| name == LOCK) {
                assert_eq!(path.metadata().unwrap().len(), 0);
                continue;
            }
            let bytes = std::fs::read(&path).unwrap();
            for word in [
                TEXT.as_bytes(),
                b"SQLite format",
                b"note 0000",
                b"mina",
                b"users.json",
            ] {
                let shown = bytes.windows(word.len()).any(|part| part == word);
                assert!(!shown, "{} shows {word:?}", path.display());
            }
        }
    }
}

fn films_with_a_start(home: &Home) -> Vec<u8> {
    let mut film = b"a new title in front".to_vec();
    film.extend(files::read(home.root().join("knowledge_graph_blobs/ab/film")).unwrap());
    film
}

#[test]
fn a_restore_brings_everything_back_and_can_itself_be_undone() {
    let home = Home::new();
    home.fill();
    let root = home.root();
    let before = home.content();
    let mut capsule = home.open();
    let first = home.take(&mut capsule, 1, Kind::Manual);
    let old_lineage = home.lineage();

    let graph = open_read_write(&root.join("knowledge_graph.sqlite")).unwrap();
    graph.execute("DELETE FROM note WHERE id<100", []).unwrap();
    drop(graph);
    open_read_write(&root.join("audit_events.sqlite"))
        .unwrap()
        .execute("INSERT INTO one VALUES('second')", [])
        .unwrap();
    files::write(root.join("users.json"), "[\"mina\",\"jun\"]").unwrap();
    files::write(root.join("knowledge_graph_blobs/ab/later"), "later").unwrap();
    std::fs::remove_file(root.join("packs/lab/records.sqlite3")).unwrap();
    let after = home.content();

    assert_eq!(
        stage(&root, &capsule, &first.id, &mut |_| true).unwrap(),
        first
    );
    assert_eq!(waiting(&root).unwrap().unwrap().snapshot, first.id);
    assert_eq!(home.content(), after, "staging changed what is in use");
    drop(capsule);
    let placed = place(&root, &home.backups(), ("later", 9))
        .unwrap()
        .unwrap();
    let mut now = home.content();
    let audit = Path::new("audit_events.sqlite");
    assert_eq!(
        now.remove(audit),
        after.get(audit).cloned(),
        "the record was turned back"
    );
    let mut wanted = before;
    wanted.remove(audit);
    assert_eq!(now, wanted);
    let copy = root.join(format!("backups/audit_events-{}.sqlite", first.id));
    assert!(open_read_only(&copy).is_ok_and(|conn| {
        conn.query_row("SELECT count(*) FROM one", [], |row| row.get::<_, i64>(0))
            .is_ok_and(|count| count == 1)
    }));
    for gone in ["cag.sqlite", "sessions.json", "ann", STAGE] {
        assert!(!root.join(gone).exists(), "{gone} stayed");
    }
    assert_ne!(home.lineage(), old_lineage);
    assert_eq!(place(&root, &home.backups(), ("later", 9)).unwrap(), None);
    let runs = std::fs::read_to_string(root.join("rust_agent_runs/one.jsonl")).unwrap();
    assert!(runs.starts_with("LATLINE1:"));

    let capsule = home.open();
    let safety = placed.safety.unwrap();
    stage(&root, &capsule, &safety, &mut |_| true).unwrap();
    drop(capsule);
    place(&root, &home.backups(), ("later", 10))
        .unwrap()
        .unwrap();
    assert_eq!(home.content(), after);
}

#[test]
fn a_restore_that_was_cut_off_at_any_step_is_finished_by_the_next_start() {
    let home = Home::new();
    home.fill();
    let root = home.root();
    let mut capsule = home.open();
    let first = home.take(&mut capsule, 1, Kind::Manual);
    let mut wanted = home.content();
    drop(capsule);
    for cut in 0..40 {
        files::write(root.join("users.json"), format!("[{cut}]")).unwrap();
        files::write(root.join("knowledge_graph_blobs/extra"), "extra").unwrap();
        open_read_write(&root.join("knowledge_graph.sqlite"))
            .unwrap()
            .execute("DELETE FROM note WHERE id=1", [])
            .unwrap();
        stage(&root, &home.open(), &first.id, &mut |_| true).unwrap();
        placing::cut_after(cut);
        let stopped = place(&root, &home.backups(), ("later", 100 + cut)).is_err();
        placing::cut_after(-1);
        let placed = place(&root, &home.backups(), ("later", 200 + cut)).unwrap();
        assert_eq!(placed.is_some(), stopped, "{cut}");
        let mut now = home.content();
        now.retain(|path, _| path.iter().next().unwrap() != "backups");
        wanted.retain(|path, _| now.contains_key(path) || !path.starts_with("backups"));
        assert_eq!(now, wanted, "{cut}");
        if !stopped {
            assert!(cut > 10, "only {cut} moves");
            return;
        }
    }
    panic!("the restore never ran to its end");
}

#[test]
fn a_backup_that_was_cut_off_is_used_by_the_next_one() {
    let home = Home::new();
    home.fill();
    let mut capsule = home.open();
    let taken = Taken {
        kind: Kind::Daily,
        note: "",
        at: "then",
        unix: 1,
    };
    let mut left = 20;
    let stopped = capsule.take(&home.root(), &taken, &mut |_| {
        left -= 1;
        left > 0
    });
    assert!(matches!(stopped, Err(CapsuleError::Stopped)));
    assert!(capsule.snapshots().unwrap().is_empty());
    let kept = capsule.stored_bytes().unwrap();
    assert!(kept > 500_000, "{kept}");
    let summary = home.take(&mut capsule, 2, Kind::Manual);
    assert!(summary.new_bytes + kept < summary.bytes + 200_000);

    let index = home.backups().join(INDEX);
    let pieces = capsule.piece_count();
    drop(capsule);
    std::fs::remove_file(&index).unwrap();
    let capsule = home.open();
    assert_eq!(capsule.piece_count(), pieces);
    std::fs::write(&index, b"garbage").unwrap();
    drop(capsule);
    let mut capsule = home.open();
    assert_eq!(capsule.piece_count(), pieces);
    assert!(home.take(&mut capsule, 3, Kind::Manual).new_bytes < 1024);
    assert!(capsule.check(&mut |_| true).unwrap().is_whole());
}

#[test]
fn a_damaged_piece_is_found_and_never_restored() {
    let home = Home::new();
    home.fill();
    let mut capsule = home.open();
    let first = home.take(&mut capsule, 1, Kind::Manual);
    let pack = packs_of(&home.backups()).remove(0);
    let mut bytes = std::fs::read(&pack).unwrap();
    bytes[5000] ^= 1;
    std::fs::write(&pack, &bytes).unwrap();
    let checked = capsule.check(&mut |_| true).unwrap();
    assert_eq!(checked.damaged_pieces, 1);
    assert_eq!(checked.damaged_snapshots, vec![first.id.clone()]);
    let refused = stage(&home.root(), &capsule, &first.id, &mut |_| true);
    assert!(
        matches!(refused, Err(CapsuleError::Damaged(_))),
        "{refused:?}"
    );
    assert!(!home.root().join(STAGE).exists());

    std::fs::write(&pack, &bytes[..bytes.len() / 2]).unwrap();
    assert!(!capsule.check(&mut |_| true).unwrap().is_whole());
    drop(capsule);
    std::fs::remove_file(home.backups().join(INDEX)).unwrap();
    let capsule = home.open();
    assert!(!capsule.check(&mut |_| true).unwrap().is_whole());
}

#[test]
fn another_computer_restores_with_the_recovery_code_and_nothing_else_opens_it() {
    let lost = Home::new();
    lost.fill();
    let mut capsule = lost.open();
    let first = lost.take(&mut capsule, 1, Kind::Manual);
    let wanted = lost.content();
    assert!(matches!(
        Capsule::open_with_code(&lost.backups(), &lost.code),
        Err(CapsuleError::Busy)
    ));
    drop(capsule);
    registry::withdraw(&lost.root());

    let new = Home::new();
    assert!(matches!(
        Capsule::open(&lost.backups(), &new.vault(), "now"),
        Err(CapsuleError::Refused(_))
    ));
    assert!(matches!(
        Capsule::open_with_code(&lost.backups(), &new.code),
        Err(CapsuleError::Vault(VaultError::WrongKey))
    ));
    let capsule = Capsule::open_with_code(&lost.backups(), &lost.code).unwrap();
    assert_eq!(capsule.snapshots().unwrap(), vec![first.clone()]);
    stage(&new.root(), &capsule, &first.id, &mut |_| true).unwrap();
    let placed = place(&new.root(), &new.backups(), ("later", 9))
        .unwrap()
        .unwrap();
    assert_eq!(placed.safety, None);
    assert_eq!(new.content(), wanted);
    assert_eq!(new.text(1).as_deref(), Some(TEXT));
    assert!(new.root().join("audit_events.sqlite").exists());
}

#[test]
fn deleting_a_backup_frees_what_only_it_needed() {
    let home = Home::new();
    home.fill();
    let mut capsule = home.open();
    let first = home.take(&mut capsule, 1, Kind::Manual);
    std::fs::remove_file(home.root().join("knowledge_graph_blobs/ab/film")).unwrap();
    let second = home.take(&mut capsule, 2, Kind::Manual);
    let kept = capsule.delete(std::slice::from_ref(&first.id)).unwrap();
    assert!(kept.freed_bytes > 1_800_000, "{kept:?}");
    assert!(matches!(
        capsule.snapshot(&first.id),
        Err(CapsuleError::Refused(_))
    ));
    assert!(capsule.check(&mut |_| true).unwrap().is_whole());
    drop(capsule);
    let mut capsule = home.open();
    stage(&home.root(), &capsule, &second.id, &mut |_| true).unwrap();
    assert!(withdraw(&home.root()).unwrap());
    assert!(!home.root().join(STAGE).exists());
    assert!(capsule.delete(&["../../users".into()]).is_err());
}

#[test]
fn erased_backups_open_with_no_key_and_leave_other_files_alone() {
    let home = Home::new();
    home.fill();
    let mut capsule = home.open();
    home.take(&mut capsule, 1, Kind::Manual);
    drop(capsule);
    std::fs::write(home.backups().join("mine.txt"), "mine").unwrap();
    let copy = home.folder.path().join("stolen");
    std::fs::create_dir(&copy).unwrap();
    for part in [MARK, INDEX] {
        std::fs::copy(home.backups().join(part), copy.join(part)).unwrap();
    }
    std::fs::create_dir(copy.join(PACKS)).unwrap();
    let code = home.vault().destroy_scopes(&[SCOPE], "now").unwrap();
    std::fs::create_dir(copy.join(lattice_vault::KEY_FOLDER)).unwrap();
    std::fs::copy(
        home.root().join("vault/keys.json"),
        copy.join("vault/keys.json"),
    )
    .unwrap();
    assert!(matches!(
        Capsule::open_with_code(&copy, &code),
        Err(CapsuleError::Vault(VaultError::Destroyed(_)))
    ));
    erase(&home.backups()).unwrap();
    let left: Vec<_> = std::fs::read_dir(home.backups()).unwrap().collect();
    assert_eq!(left.len(), 1);
}

#[test]
fn a_snapshot_cannot_name_a_place_outside_of_the_data_folder() {
    let entry = |path: &str, database: bool| -> Entry {
        let form = if database {
            serde_json::json!({"database": {"page_size": 4096}})
        } else {
            serde_json::json!("file")
        };
        serde_json::from_value(
            serde_json::json!({"path": path, "size": 1, "form": form, "lists": []}),
        )
        .unwrap()
    };
    for (path, database, allowed) in [
        ("knowledge_graph.sqlite", true, true),
        ("packs/a/b.sqlite3", true, true),
        ("users.json", false, true),
        ("screen_macros.json", false, true),
        ("knowledge_graph_blobs/a/b", false, true),
        ("../users.json", false, false),
        ("/etc/users.json", false, false),
        ("knowledge_graph_blobs/../../x", false, false),
        ("knowledge_graph_blobs/..\\..\\x", false, false),
        ("vault/keys.json", false, false),
        ("install_token", false, false),
        ("sessions.json", false, false),
        ("observation.json", false, false),
        ("device_sync.sqlite", true, false),
        ("backups/a.sqlite", true, false),
        ("", false, false),
    ] {
        let place = restore::place_of(&entry(path, database));
        assert_eq!(place.is_ok(), allowed, "{path}: {place:?}");
    }
}
