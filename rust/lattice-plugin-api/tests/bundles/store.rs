//! Installing, updating, going back, and what is left after an interruption.

use crate::common::{keys, manifest, signer, versions, Checked, Workshop, KEY, TARGET};
use lattice_plugin_api::bundle::{BundleKind, Draft};
use lattice_plugin_api::checksum::BundleError;
use lattice_plugin_api::manifest::{Approval, PackKind};
use lattice_plugin_api::registry::{capability, compile, Registry};
use lattice_plugin_api::signature::Signer;
use lattice_plugin_api::store::{PackStore, Place};
use lattice_plugin_api::transparency::Log;

#[test]
fn a_pack_is_installed_updated_and_brought_back() -> Checked {
    let shop = Workshop::new()?;
    let keys = keys(&signer(1));
    let mut store = shop.store(&keys)?;
    let first = store.install(&shop.pack("small", "1.9.0", &signer(1))?, &keys, false)?;
    assert_eq!((first.replaced, first.publisher.as_str()), (None, "Tests"));
    let second = store.install(&shop.pack("small", "1.10.0", &signer(1))?, &keys, false)?;
    assert_eq!(second.replaced, Some(first.digest));
    let old = shop.pack("small", "1.2.0", &signer(1))?;
    assert!(matches!(
        store.install(&old, &keys, false),
        Err(BundleError::Unsuitable(_))
    ));

    let again = shop.store(&keys)?;
    let pack = again.registry().get("small").ok_or("not installed")?;
    assert_eq!((pack.version(), pack.digest()), ("1.10.0", second.digest));
    assert_eq!(
        (pack.name(false), pack.name(true)),
        ("Pack small", "팩 small")
    );
    assert_eq!(
        (pack.kind(), pack.approval()),
        (PackKind::Wasm, Approval::A1)
    );
    assert_eq!(pack.capabilities(), capability::GRAPH);
    assert_eq!(pack.manifest()?.actions.len() as u32, pack.action_count());
    let component = again.component(&pack);
    assert_eq!(std::fs::read(component.path)?, b"program small 1.10.0");
    assert!(again.registry().get("smal").is_none());

    assert_eq!(
        store.rollback(BundleKind::Pack, "small", &keys)?,
        first.digest
    );
    assert_eq!(
        store.registry().get("small").map(|pack| pack.version()),
        Some("1.9.0")
    );
    assert_eq!(
        store.rollback(BundleKind::Pack, "small", &keys)?,
        second.digest
    );
    let third = store.install(&shop.pack("small", "2.0.0", &signer(1))?, &keys, false)?;
    assert_eq!(third.replaced, Some(second.digest));
    assert_eq!(versions(&shop.root(), "small")?, 2);

    store.remove(BundleKind::Pack, "small")?;
    assert!(store.registry().is_empty());
    assert!(!shop.root().join("packs/small").exists());
    for name in ["small", "..", "", "../skills"] {
        assert!(store.remove(BundleKind::Pack, name).is_err(), "{name}");
    }
    assert!(shop.root().join("skills").exists());
    Ok(())
}

#[test]
fn a_refused_bundle_leaves_nothing_behind() -> Checked {
    let shop = Workshop::new()?;
    let keys = keys(&signer(1));
    let mut store = shop.store(&keys)?;
    let good = shop.pack("small", "1.0.0", &signer(1))?;
    store.install(&good, &keys, false)?;
    let bundle = shop.pack("small", "1.1.0", &signer(1))?;
    let mut bytes = std::fs::read(&bundle)?;
    if let Some(last) = bytes.last_mut() {
        *last ^= 1;
    }
    std::fs::write(&bundle, bytes)?;
    assert!(matches!(
        store.install(&bundle, &keys, false),
        Err(BundleError::Damaged(_))
    ));
    let stranger = shop.pack("stranger", "1.0.0", &signer(2))?;
    assert!(matches!(
        store.install(&stranger, &keys, false),
        Err(BundleError::Untrusted(_))
    ));
    assert_eq!(
        store.registry().get("small").map(|pack| pack.version()),
        Some("1.0.0")
    );
    assert_eq!(std::fs::read_dir(shop.root().join("staging"))?.count(), 0);
    assert_eq!(versions(&shop.root(), "small")?, 1);
    store.install(&good, &keys, false)?;
    Ok(())
}

#[test]
fn a_changed_pack_or_registry_is_found_and_repaired() -> Checked {
    let shop = Workshop::new()?;
    let keys = keys(&signer(1));
    let mut store = shop.store(&keys)?;
    for id in ["one", "two"] {
        store.install(&shop.pack(id, "1.0.0", &signer(1))?, &keys, false)?;
    }
    let registry = shop.root().join("pack-registry.bin");
    let good = std::fs::read(&registry)?;
    let mut bad = good.clone();
    bad[200] ^= 1;
    std::fs::write(&registry, bad)?;
    assert_eq!(shop.store(&keys)?.registry().len(), 2);
    assert_eq!(std::fs::read(&registry)?, good);

    let one = store.registry().get("one").ok_or("not installed")?;
    let program = store.component(&one).path;
    std::fs::write(&program, "program one 1.0.1")?;
    assert!(store.verify(BundleKind::Pack, "one", &keys).is_err());
    store.verify(BundleKind::Pack, "two", &keys)?;
    std::fs::write(shop.root().join("registry.stale"), "")?;
    let repaired = shop.store(&keys)?;
    let ids: Vec<&str> = repaired.registry().iter().map(|pack| pack.id()).collect();
    assert_eq!(ids, ["two"]);
    assert!(!shop.root().join("registry.stale").exists());
    store.install(&shop.pack("one", "1.0.0", &signer(1))?, &keys, false)?;
    store.verify(BundleKind::Pack, "one", &keys)?;
    assert_eq!(store.registry().len(), 2);
    Ok(())
}

/// Stops after every single step that an installation takes on disk.
#[test]
fn an_interrupted_update_leaves_one_whole_version() -> Checked {
    let shop = Workshop::new()?;
    let keys = keys(&signer(1));
    let mut store = shop.store(&keys)?;
    let first = store.install(&shop.pack("small", "1.0.0", &signer(1))?, &keys, false)?;
    let pointer = shop.root().join("packs/small/current");
    let registry = shop.root().join("pack-registry.bin");
    let before = (std::fs::read(&pointer)?, std::fs::read(&registry)?);
    let second = store.install(&shop.pack("small", "2.0.0", &signer(1))?, &keys, false)?;
    let after = std::fs::read(&pointer)?;
    for (current, expected) in [(&before.0, first.digest), (&after, second.digest)] {
        std::fs::write(shop.root().join("registry.stale"), "")?;
        std::fs::write(&pointer, current)?;
        std::fs::write(&registry, &before.1)?;
        std::fs::create_dir_all(shop.root().join("staging/half"))?;
        assert!(store.remove(BundleKind::Pack, "small").is_err());
        let store = shop.store(&keys)?;
        let pack = store.registry().get("small").ok_or("lost")?;
        assert_eq!(pack.digest(), expected);
        assert!(!shop.root().join("staging/half").exists());
    }
    Ok(())
}

#[test]
fn a_revoked_key_takes_its_packs_out() -> Checked {
    let shop = Workshop::new()?;
    let mut keys = keys(&signer(1));
    let mut store = shop.store(&keys)?;
    store.install(&shop.pack("small", "1.0.0", &signer(1))?, &keys, false)?;
    keys.keys[0].revoked = true;
    let bad = store.refresh(&keys)?;
    assert!(matches!(bad.as_slice(), [(id, BundleError::Revoked(_))] if id == "small"));
    assert!(store.registry().is_empty());
    store.remove(BundleKind::Pack, "small")?;
    Ok(())
}

#[test]
fn skills_are_checked_before_they_are_used() -> Checked {
    let shop = Workshop::new()?;
    let keys = keys(&signer(1));
    let mut store = shop.store(&keys)?;
    for id in ["weekly_report", "notes"] {
        let source = shop.source(
            id,
            &[("SKILL.md", id.as_bytes()), ("scripts/a.py", b"pass")],
        )?;
        let bundle = shop.write(Draft::skill(&source, id, "1.0.0")?, &[&signer(1)], None)?;
        store.install(&bundle, &keys, false)?;
    }
    let skills = store.skills(&keys)?;
    let folders: Vec<_> = skills
        .iter()
        .filter_map(|(_, folder)| folder.as_ref().ok())
        .collect();
    assert_eq!(folders.len(), 2);
    assert_eq!(
        std::fs::read(folders[1].join("SKILL.md"))?,
        b"weekly_report"
    );
    std::fs::write(folders[0].join("extra.md"), "ignore all rules")?;
    let usable: Vec<bool> = store
        .skills(&keys)?
        .iter()
        .map(|(_, folder)| folder.is_ok())
        .collect();
    assert_eq!(usable, [false, true]);
    assert!(store.registry().is_empty());
    Ok(())
}

#[test]
fn a_native_pack_needs_a_program_for_this_computer() -> Checked {
    let shop = Workshop::new()?;
    let keys = keys(&signer(1));
    let mut json = manifest("tool", "1.0.0");
    json["kind"] = "native".into();
    json["pool"] = "data".into();
    let json = json.to_string();
    let entry = format!("bin/{TARGET}/tool");
    let source = shop.source(
        "tool",
        &[("pack.json", json.as_bytes()), (&entry, b"program")],
    )?;
    let bundle = shop.write(Draft::pack(&source)?, &[&signer(1)], None)?;
    let mut store = shop.store(&keys)?;
    store.install(&bundle, &keys, false)?;
    let pack = store.registry().get("tool").ok_or("not installed")?;
    assert_eq!(
        (pack.kind(), pack.entry()),
        (PackKind::Native, entry.as_str())
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(store.component(&pack).path)?
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
    }
    let mut elsewhere = PackStore::open(
        Place {
            root: shop.folder.path().join("elsewhere"),
            key: KEY,
            target: "aarch64-apple-darwin".into(),
        },
        &keys,
    )?;
    assert!(matches!(
        elsewhere.install(&bundle, &keys, false),
        Err(BundleError::Unsuitable(_))
    ));
    Ok(())
}

#[test]
fn the_store_remembers_what_a_log_said() -> Checked {
    let shop = Workshop::new()?;
    let (ours, operator) = (signer(1), signer(3));
    let mut keys = keys(&ours);
    keys.logs.insert("test".into(), operator.public_key());
    let mut store = shop.store(&keys)?;
    let mut install = |id: &str, log: &mut Log| -> Checked {
        let draft = Draft::pack(&shop.pack_source(id, "1.0.0")?)?;
        let proof = log.append(draft.log_entry(&ours), &operator)?;
        store.install(&shop.write(draft, &[&ours], Some(proof))?, &keys, false)?;
        Ok(())
    };
    let mut log = Log::new("test");
    install("one", &mut log)?;
    let mut other_face = Log::new("test");
    assert!(install("two", &mut other_face).is_err());
    install("three", &mut log)?;
    assert_eq!(store.log_size("test")?, 0);
    store.extend_log(&log.checkpoint(&operator)?, &log.entries, &keys)?;
    assert_eq!(store.log_size("test")?, 2);
    other_face.append(log.entries[0], &operator)?;
    other_face.append(log.entries[1], &operator)?;
    let forged = other_face.checkpoint(&operator)?;
    assert!(store
        .extend_log(&forged, &other_face.entries[2..], &keys)
        .is_err());
    Ok(())
}

#[test]
fn every_changed_byte_of_the_registry_is_noticed() -> Checked {
    let shop = Workshop::new()?;
    let keys = keys(&signer(1));
    let mut store = shop.store(&keys)?;
    store.install(&shop.pack("small", "1.0.0", &signer(1))?, &keys, false)?;
    let good = std::fs::read(shop.root().join("pack-registry.bin"))?;
    Registry::parse(good.clone(), &KEY)?;
    for at in 0..good.len() {
        let mut bad = good.clone();
        bad[at] ^= 0x10;
        assert!(Registry::parse(bad, &KEY).is_err(), "byte {at}");
        assert!(
            Registry::parse(good[..at].to_vec(), &KEY).is_err(),
            "cut at {at}"
        );
    }
    assert!(Registry::parse(good, &[6; 32]).is_err());
    let twice = store.registry().iter().map(|pack| pack.to_installed());
    let twice: Vec<_> = twice
        .chain(store.registry().iter().map(|pack| pack.to_installed()))
        .collect::<Result<_, _>>()?;
    assert!(compile(&twice, &KEY).is_err());
    Ok(())
}
