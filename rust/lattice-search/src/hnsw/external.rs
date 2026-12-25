use super::{snapshot_v2, NativeHnswGraph, SnapshotError, StoredSnapshot, MAX_LEVEL};
use lattice_vault::files;
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(serde::Serialize, serde::Deserialize)]
struct Index {
    token: String,
    entry: Option<usize>,
    nodes: Vec<(String, String, bool, u8)>,
}

fn file(db: &Path, model: &str, dim: usize) -> PathBuf {
    let key = Sha256::digest(format!("{db:?}/{model}/{dim}"));
    db.with_file_name("ann").join(format!(
        "{:032x}.v2",
        u128::from_le_bytes(
            key.as_slice()
                .first_chunk::<16>()
                .copied()
                .unwrap_or_default()
        )
    ))
}
fn err(e: impl ToString) -> SnapshotError {
    SnapshotError(e.to_string())
}

pub(super) fn save(
    db: &Path,
    model: &str,
    graph: &NativeHnswGraph,
    token: &str,
) -> Result<(), SnapshotError> {
    let path = file(db, model, graph.dim());
    fs::create_dir_all(db.with_file_name("ann")).map_err(err)?;
    let lock = fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension("lock"))
        .map_err(err)?;
    lock.lock().map_err(err)?;
    graph.save_v2_snapshot(&path)?;
    let index = Index {
        token: token.into(),
        entry: graph.entry,
        nodes: graph
            .meta
            .iter()
            .map(|n| {
                (
                    n.item_id.to_string(),
                    n.text_hash.to_string(),
                    n.deleted,
                    n.level,
                )
            })
            .collect(),
    };
    let mut meta = serde_json::to_vec(&index).map_err(err)?;
    let digest = Sha256::new()
        .chain_update(files::read(&path).map_err(err)?)
        .chain_update(&meta)
        .finalize();
    meta.extend_from_slice(&digest);
    files::write(path.with_extension("index"), meta).map_err(err)
}

/// Whether an index file is the one its description was written for.
fn described(path: &Path) -> Result<Vec<u8>, SnapshotError> {
    let mut meta = files::read(path.with_extension("index")).map_err(err)?;
    let hash = meta.split_off(meta.len().saturating_sub(32));
    let digest = Sha256::new()
        .chain_update(files::read(path).map_err(err)?)
        .chain_update(&meta)
        .finalize();
    if digest.as_slice() != hash {
        return Err(err("ANN metadata mismatch"));
    }
    Ok(meta)
}

/// How many index files lie beside the store, and which of them cannot be read.
pub(super) fn unreadable(db: &Path) -> (usize, Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(db.with_file_name("ann")) else {
        return (0, Vec::new());
    };
    let files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|kind| kind == "v2"))
        .collect();
    let checked = files.len();
    let damaged = files
        .into_iter()
        .filter(|path| {
            described(path)
                .and_then(|json| serde_json::from_slice::<Index>(&json).map_err(err))
                .is_err()
                || snapshot_v2::read_v2_file(path).is_err()
        })
        .collect();
    (checked, damaged)
}

pub(super) fn load(
    db: &Path,
    model: &str,
    dim: usize,
) -> Result<Option<StoredSnapshot>, SnapshotError> {
    let path = file(db, model, dim);
    if !path.exists() {
        return Ok(None);
    }
    let lock = fs::File::open(path.with_extension("lock")).map_err(err)?;
    lock.lock_shared().map_err(err)?;
    let index: Index = serde_json::from_slice(&described(&path)?).map_err(err)?;
    let data = snapshot_v2::read_v2_file(&path)?;
    let count = index.nodes.len();
    if data.arena.dim() != dim
        || data.arena.len() != count
        || index.entry.is_some_and(|i| i >= count)
    {
        return Err(err("invalid ANN dimensions"));
    }
    let mut graph = NativeHnswGraph::with_precision(dim, data.arena.precision());
    for (i, (id, text, deleted, level)) in index.nodes.into_iter().enumerate() {
        let level = usize::from(level);
        if level > MAX_LEVEL || level >= data.layers.len() {
            return Err(err("invalid ANN level"));
        }
        graph.push_restored(id, text, deleted, level);
        graph.restore_vector(&data.arena.row(i));
        for (layer, links) in data.layers.iter().enumerate().take(level + 1) {
            let neighbors = links.neighbors_of(i);
            if neighbors.iter().any(|&n| n as usize >= count)
                || !graph.restore_links(i, layer, neighbors)
            {
                return Err(err("invalid ANN links"));
            }
        }
    }
    graph.restore_entry(index.entry, data.layers.len().saturating_sub(1));
    Ok(Some(StoredSnapshot {
        graph,
        watermark: index.token,
    }))
}

#[test]
fn small_updates_wait_for_flush_and_restore_external_pages() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("graph.sqlite");
    let mut graph = NativeHnswGraph::new(2);
    graph.upsert("a".into(), "1".into(), &[1., 0.]);
    save(&db, "m", &graph, "one").unwrap();
    graph.upsert("b".into(), "2".into(), &[0., 1.]);
    save(&db, "m", &graph, "two").unwrap();
    let restored = load(&db, "m", 2).unwrap().unwrap();
    assert_eq!(restored.watermark, "two");
    assert_eq!(restored.graph.query(&[0., 1.], 1), ["b"]);
    assert!(!db.exists());
}
