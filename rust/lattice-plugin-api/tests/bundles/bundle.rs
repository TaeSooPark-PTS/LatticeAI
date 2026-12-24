//! Nobody can change a bundle, and only trusted keys count.

use crate::common::{keys, manifest, signer, trusted, Checked, Workshop};
use lattice_plugin_api::bundle::{is_safe_path, Draft, VerifiedBundle};
use lattice_plugin_api::checksum::{BundleError, BundleResult};
use lattice_plugin_api::signature::{KeyRing, Signer, StaticKeys};
use lattice_plugin_api::transparency::Log;

fn unpack(bytes: &[u8], keys: &dyn KeyRing, folder: &std::path::Path) -> BundleResult {
    if folder.exists() {
        std::fs::remove_dir_all(folder)?;
    }
    VerifiedBundle::read(bytes, keys)?.extract(folder)?;
    Ok(())
}

#[test]
fn every_changed_byte_is_noticed() -> Checked {
    let shop = Workshop::new()?;
    let signer = signer(1);
    let mut keys = keys(&signer);
    keys.logs.insert("test".into(), signer.public_key());
    let draft = Draft::pack(&shop.pack_source("small", "1.0.0")?)?;
    let mut log = Log::new("test");
    log.append(draft.digest(), &signer)?;
    let proof = log.append(draft.log_entry(&signer), &signer)?;
    let good = std::fs::read(shop.write(draft, &[&signer], Some(proof))?)?;
    let folder = shop.folder.path().join("out");
    unpack(&good, &keys, &folder)?;
    assert_eq!(
        std::fs::read(folder.join("pack.wasm"))?,
        b"program small 1.0.0"
    );
    let mut accepted = Vec::new();
    for at in 0..good.len() {
        for change in [0x01, 0x20, 0x80] {
            let mut bad = good.clone();
            bad[at] ^= change;
            if unpack(&bad, &keys, &folder).is_ok() {
                accepted.push(at);
            }
        }
        assert!(unpack(&good[..at], &keys, &folder).is_err(), "cut at {at}");
    }
    assert_eq!(accepted, Vec::<usize>::new());
    let longer = [good.as_slice(), b"x"].concat();
    assert!(unpack(&longer, &keys, &folder).is_err());
    Ok(())
}

#[test]
fn only_a_trusted_key_of_the_right_kind_counts() -> Checked {
    let shop = Workshop::new()?;
    let (ours, theirs) = (signer(1), signer(2));
    let bundle = shop.pack("small", "1.0.0", &ours)?;
    let open = |keys: &StaticKeys| VerifiedBundle::open(&bundle, keys).map(|_| ());
    open(&keys(&ours))?;
    assert!(matches!(
        open(&keys(&theirs)),
        Err(BundleError::Untrusted(_))
    ));
    let mut skills_only = trusted(&ours);
    skills_only
        .kinds
        .retain(|kind| *kind != lattice_plugin_api::bundle::BundleKind::Pack);
    let mut revoked = trusted(&ours);
    revoked.revoked = true;
    let mut logged = trusted(&ours);
    logged.needs_log = true;
    let with = |key| StaticKeys {
        keys: vec![key],
        ..StaticKeys::default()
    };
    assert!(matches!(
        open(&with(skills_only)),
        Err(BundleError::Untrusted(_))
    ));
    assert!(matches!(open(&with(revoked)), Err(BundleError::Revoked(_))));
    assert!(matches!(
        open(&with(logged)),
        Err(BundleError::Untrusted(_))
    ));
    let digest = VerifiedBundle::open(&bundle, &keys(&ours))?.head().digest();
    let mut taken_back = keys(&ours);
    taken_back.revoked_bundles.push(digest);
    assert!(matches!(open(&taken_back), Err(BundleError::Revoked(_))));
    Ok(())
}

#[test]
fn a_key_can_require_the_log_and_a_second_key_can_vouch() -> Checked {
    let shop = Workshop::new()?;
    let (ours, second, operator) = (signer(1), signer(2), signer(3));
    let mut keys = keys(&ours);
    keys.keys[0].needs_log = true;
    keys.logs.insert("test".into(), operator.public_key());
    let source = shop.pack_source("small", "1.0.0")?;
    let mut log = Log::new("test");
    let proof = {
        let draft = Draft::pack(&source)?;
        log.append(draft.log_entry(&ours), &operator)?
    };
    let logged = shop.write(
        Draft::pack(&source)?,
        &[&second, &ours],
        Some(proof.clone()),
    )?;
    assert_eq!(VerifiedBundle::open(&logged, &keys)?.publisher(), "Tests");
    let other = Draft::pack(&shop.pack_source("other", "1.0.0")?)?;
    let borrowed = shop.write(other, &[&ours], Some(proof))?;
    assert!(VerifiedBundle::open(&borrowed, &keys).is_err());
    let bare = shop.write(Draft::pack(&source)?, &[&ours, &second], None)?;
    assert!(VerifiedBundle::open(&bare, &keys).is_err());
    keys.keys.push(trusted(&second));
    VerifiedBundle::open(&bare, &keys)?;
    Ok(())
}

#[test]
fn a_bundle_must_be_what_it_says() -> Checked {
    let shop = Workshop::new()?;
    let json = manifest("small", "1.0.0").to_string();
    let no_program = shop.source("empty", &[("pack.json", json.as_bytes())])?;
    let bundle = shop.write(Draft::pack(&no_program)?, &[&signer(1)], None)?;
    let folder = shop.folder.path().join("out");
    let result = VerifiedBundle::open(&bundle, &keys(&signer(1)))?.extract(&folder);
    assert!(matches!(result, Err(BundleError::Damaged(_))));
    let skill = shop.source("skill", &[("notes.md", b"text")])?;
    assert!(Draft::skill(&skill, "my_skill", "1.0.0").is_err());
    assert!(Draft::pack(&skill).is_err());
    #[cfg(unix)]
    {
        let linked = shop.source("linked", &[("SKILL.md", b"text")])?;
        std::os::unix::fs::symlink("/etc/passwd", linked.join("secret"))?;
        assert!(Draft::skill(&linked, "my_skill", "1.0.0").is_err());
    }
    Ok(())
}

#[test]
fn paths_stay_in_their_folder() {
    for path in ["pack.json", "bin/x86_64-pc-windows-msvc/a.exe", "a/b/c.txt"] {
        assert!(is_safe_path(path), "{path}");
    }
    for path in [
        "",
        "/etc/passwd",
        "../a",
        "a/../b",
        "a//b",
        "a/",
        "./a",
        "a\\b",
        "C:/a",
        "a/nul",
        "보고서",
    ] {
        assert!(!is_safe_path(path), "{path}");
    }
}
