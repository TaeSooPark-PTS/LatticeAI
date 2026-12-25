use lattice_base::resource::kv::EngineIdentity;
use lattice_base::runtime::epoch::ScopedKey;

use super::*;

const SECRET: &[u8] = b"the plan nobody may read";

fn at(seq: u64) -> LogPosition {
    LogPosition {
        lineage: [7; 16],
        seq,
    }
}

fn key(workspace: &str, who: &str) -> PrefixKey {
    PrefixKey {
        engine: EngineIdentity::new("m", "t", "c", "q8"),
        scope: ScopedKey::new(workspace, &[who]),
    }
}

struct Place {
    dir: tempfile::TempDir,
    vault: Arc<Vault>,
    store: Arc<KvSessionStore>,
}

fn place(budget: u64) -> Place {
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var(lattice_vault::device::KEYSTORE_ENV, "software");
    let vault = Arc::new(Vault::create(dir.path(), "now").unwrap().vault);
    let store = Arc::new(KvSessionStore::new(dir.path(), budget));
    Place { dir, vault, store }
}

impl Place {
    fn put(&self, key: &PrefixKey, plain: &[u8]) {
        self.store
            .store(&self.vault, key, at(3), &mut &*plain)
            .unwrap();
    }

    fn get(&self, key: &PrefixKey) -> Option<Vec<u8>> {
        let mut plain = Vec::new();
        self.store
            .load(&self.vault, key, |since| since == at(3), &mut plain)
            .is_ok_and(|found| found)
            .then_some(plain)
    }
}

/// Windows lets only a program that may write a file change its times.
fn used_at(path: &Path, time: SystemTime) {
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(time).unwrap();
}

#[test]
fn a_slot_is_unreadable_on_disk_and_only_opens_under_its_own_key() {
    let place = place(1 << 20);
    let ann = key("kv-a", "ann");
    place.put(&ann, SECRET);
    for (path, _) in slots(place.dir.path()) {
        let bytes = fs::read(path).unwrap();
        assert!(!bytes.windows(SECRET.len()).any(|part| part == SECRET));
    }
    assert_eq!(place.get(&ann).as_deref(), Some(SECRET));
    assert_eq!(place.get(&key("kv-a", "bob")), None);
    let mut other = ann.clone();
    other.engine = EngineIdentity::new("m", "t", "c", "f16");
    assert_eq!(place.get(&other), None);
    let stolen = place.store.slot_path(&other);
    fs::create_dir_all(stolen.parent().unwrap()).unwrap();
    fs::copy(place.store.slot_path(&ann), &stolen).unwrap();
    assert_eq!(place.get(&other), None, "the seal names another model");
    assert!(!stolen.exists());
    assert_eq!(place.get(&ann).as_deref(), Some(SECRET));
}

#[test]
fn a_slot_goes_when_it_may_not_be_used_or_is_damaged() {
    let place = place(1 << 20);
    let ann = key("kv-b", "ann");
    let mut out = Vec::new();
    place.put(&ann, SECRET);
    assert!(!place
        .store
        .load(&place.vault, &ann, |_| false, &mut out)
        .unwrap());
    assert!(out.is_empty());
    assert_eq!(place.get(&ann), None, "a refused slot is deleted");

    place.put(&ann, SECRET);
    let path = place.store.slot_path(&ann);
    let whole = fs::read(&path).unwrap();
    fs::write(&path, &whole[..whole.len() - 1]).unwrap();
    assert_eq!(place.get(&ann), None);
    assert!(!path.exists());

    place.put(&ann, SECRET);
    let old = SystemTime::now() - LIFETIME * 2;
    used_at(&path, old);
    assert_eq!(place.get(&ann), None);
    assert!(!path.exists());
}

#[test]
fn a_workspace_can_be_deleted_or_lose_its_key_without_touching_others() {
    let place = place(1 << 20);
    let (a, b, c) = (key("kv-c", "ann"), key("kv-d", "ann"), key("kv-e", "ann"));
    for slot in [&a, &b, &c] {
        place.put(slot, SECRET);
    }
    assert_eq!(place.store.purge_workspace("kv-c").unwrap(), 1);
    assert_eq!(place.get(&a), None);
    let copy = fs::read(place.store.slot_path(&b)).unwrap();
    let scope = key_scope(epoch::workspace_tag("kv-d"));
    place.vault.destroy_scopes(&[&scope], "later").unwrap();
    assert_eq!(place.get(&b), None, "a new key doesn't open an old slot");
    fs::write(place.store.slot_path(&b), copy).unwrap();
    place.store.sweep(Some(&place.vault), |_, _| true).unwrap();
    assert!(!place.store.slot_path(&b).exists());
    assert_eq!(place.get(&c).as_deref(), Some(SECRET));
    let kept = place.store.total_bytes();
    let elsewhere = |_, workspace| workspace != epoch::workspace_tag("kv-c");
    place.store.sweep(Some(&place.vault), elsewhere).unwrap();
    assert_eq!(place.store.total_bytes(), kept);
    let gone = |since, workspace| since == at(3) && workspace != epoch::workspace_tag("kv-e");
    place.store.sweep(Some(&place.vault), gone).unwrap();
    assert_eq!(place.store.total_bytes(), 0);
    place.put(&c, SECRET);
    place.store.sweep(None, |_, _| true).unwrap();
    assert_eq!(place.store.total_bytes(), 0);
}

#[test]
fn the_least_recently_used_slots_make_room() {
    let place = place(2_500);
    let all: Vec<_> = ["one", "two", "three"].map(|who| key("kv-f", who)).into();
    let hour = Duration::from_secs(3_600);
    for (at, slot) in all.iter().enumerate() {
        let path = place.store.slot_path(slot);
        if at == 2 {
            assert!(place.get(&all[0]).is_some());
        }
        place.put(slot, &[7; 1_000]);
        if at < 2 {
            let used = SystemTime::now() - hour * (4 - u32::try_from(at).unwrap());
            used_at(&path, used);
        }
    }
    let left: Vec<_> = all.iter().map(|slot| place.get(slot).is_some()).collect();
    assert_eq!(left, [true, false, true]);
}

#[cfg(target_os = "linux")]
mod keeper {
    use std::sync::Mutex;

    use super::*;

    #[derive(Default)]
    struct Log(Mutex<Option<u64>>);

    impl WithdrawalLog for Log {
        fn follow(&self) -> Option<LogPosition> {
            Some(at(3))
        }

        fn holds(&self, since: LogPosition, _workspace: u64) -> bool {
            let withdrawn = *self.0.lock().unwrap();
            withdrawn.is_none_or(|seq| seq <= since.seq)
        }
    }

    #[test]
    fn the_keeper_moves_slots_through_memory_and_asks_the_log() {
        let place = place(1 << 20);
        let log = Arc::new(Log::default());
        let open = || KvKeeper::open(Arc::clone(&place.store), log.clone());
        assert!(open().is_none(), "an unprotected folder keeps nothing");
        registry::publish(&place.vault);
        let keeper = open().unwrap();
        assert!(!keeper.folder().starts_with(place.dir.path()));
        let ann = key("kv-g", "ann");
        let ram = |name: &str| keeper.folder().join(name);
        fs::write(ram("out"), SECRET).unwrap();
        assert!(keeper.keep(&ann, "out"));
        assert!(keeper.recall(&ann, "in"));
        assert_eq!(fs::read(ram("in")).unwrap(), SECRET);
        *log.0.lock().unwrap() = Some(4);
        assert!(!keeper.recall(&ann, "again"));
        assert_eq!(place.store.total_bytes(), 0);

        *log.0.lock().unwrap() = None;
        epoch::retire_workspace("kv-g");
        assert!(!keeper.keep(&ann, "out"), "its records were withdrawn");
        let ann = key("kv-g", "ann");
        assert!(keeper.keep(&ann, "out") && place.store.total_bytes() > 0);
        epoch::advance_policy();
        assert_eq!(place.store.total_bytes(), 0);
        registry::withdraw(place.dir.path());
    }
}
