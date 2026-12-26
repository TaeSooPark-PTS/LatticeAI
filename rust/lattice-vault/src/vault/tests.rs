use super::*;

const NOW: &str = "2026-01-01T00:00:00Z";

fn software_only() {
    std::env::set_var(device::KEYSTORE_ENV, "software");
}

fn made(root: &Path) -> Opened {
    software_only();
    Vault::create(root, NOW).unwrap()
}

#[test]
fn the_device_and_the_recovery_code_open_the_same_keys() {
    let dir = tempfile::tempdir().unwrap();
    let made = made(dir.path());
    let salt = made.vault.new_database_salt().unwrap();
    let key = made.vault.database_key(&salt).unwrap();
    let on_device = Vault::open_on_device(dir.path()).unwrap();
    assert_eq!(on_device.database_key(&salt).unwrap().bytes(), key.bytes());
    let with_code = Vault::open_with_code(dir.path(), &made.recovery_code.to_lowercase()).unwrap();
    assert_eq!(with_code.database_key(&salt).unwrap().bytes(), key.bytes());
    assert_eq!(
        Vault::ways_in(dir.path()).unwrap(),
        [WayIn::Device(Keystore::Software), WayIn::Recovery]
    );
}

#[test]
fn a_lost_device_key_or_a_wrong_code_opens_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let made = made(dir.path());
    let other = recovery::new_code().unwrap();
    assert_eq!(
        Vault::open_with_code(dir.path(), &other).unwrap_err(),
        VaultError::WrongKey
    );
    for file in std::fs::read_dir(keyfile::folder(dir.path())).unwrap() {
        let file = file.unwrap().path();
        if file.extension().is_some_and(|end| end == "device-key") {
            std::fs::remove_file(file).unwrap();
        }
    }
    assert!(matches!(
        Vault::open_on_device(dir.path()),
        Err(VaultError::Keystore(_))
    ));
    let vault = Vault::open_with_code(dir.path(), &made.recovery_code).unwrap();
    vault.trust_this_device(NOW).unwrap();
    assert!(Vault::open_on_device(dir.path()).is_ok());
}

#[test]
fn no_secret_is_readable_in_the_key_file() {
    let dir = tempfile::tempdir().unwrap();
    let made = made(dir.path());
    let scope = made.vault.scope_key("workspace:a").unwrap();
    let text = std::fs::read_to_string(keyfile::path(dir.path())).unwrap();
    use base64::Engine as _;
    let shown = base64::engine::general_purpose::STANDARD.encode(scope.bytes());
    assert!(!text.contains(&shown[..40]));
    assert!(!text.contains(&*made.recovery_code));
    assert!(!text.contains("workspace:a"));
}

#[test]
fn a_changed_key_file_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    made(dir.path());
    let path = keyfile::path(dir.path());
    let mut file = KeyFile::read(dir.path()).unwrap().unwrap();
    let last = file.ring.len() - 1;
    file.ring[last] ^= 1;
    file.write(dir.path()).unwrap();
    assert!(matches!(
        Vault::open_on_device(dir.path()),
        Err(VaultError::Damaged(_))
    ));
    std::fs::write(&path, "{").unwrap();
    assert!(matches!(
        Vault::open_on_device(dir.path()),
        Err(VaultError::Damaged(_))
    ));
}

#[test]
fn an_old_key_file_cannot_bring_a_destroyed_scope_back_on_this_device() {
    let dir = tempfile::tempdir().unwrap();
    let made = made(dir.path());
    let key = made.vault.scope_key("workspace:a").unwrap();
    made.vault.scope_key("workspace:b").unwrap();
    let sealed = sealed::seal(&key, b"", b"note").unwrap();
    let old = std::fs::read(keyfile::path(dir.path())).unwrap();

    let code = made.vault.destroy_scopes(&["workspace:a"], NOW).unwrap();
    assert_eq!(
        made.vault.key_named(key.id()).unwrap_err(),
        VaultError::Destroyed("workspace:a".into())
    );
    assert!(sealed::open(&made.vault.scope_key("workspace:a").unwrap(), b"", &sealed).is_err());
    assert!(Vault::open_with_code(dir.path(), &made.recovery_code).is_err());
    assert!(Vault::open_with_code(dir.path(), &code).is_ok());

    std::fs::write(keyfile::path(dir.path()), old).unwrap();
    assert!(Vault::open_on_device(dir.path()).is_err());
    assert!(Vault::open_with_code(dir.path(), &code).is_err());
}

#[test]
fn a_key_change_keeps_both_keys_until_it_is_finished() {
    let dir = tempfile::tempdir().unwrap();
    let made = made(dir.path());
    let old = made.vault.new_database_salt().unwrap();
    made.vault.begin_key_change().unwrap();
    assert!(made.vault.database_key(&old).is_ok());
    assert!(!made.vault.is_current(&old));
    let again = Vault::open_on_device(dir.path()).unwrap();
    assert_eq!(again.intent(), Intent::ChangeKey);
    assert_eq!(again.finish_key_change().unwrap(), 1);
    assert!(matches!(
        again.database_key(&old),
        Err(VaultError::Destroyed(_))
    ));
}

#[test]
fn a_passkey_opens_the_folder_with_its_secret_only() {
    let dir = tempfile::tempdir().unwrap();
    let made = made(dir.path());
    let passkey = Passkey {
        id: "abc".into(),
        label: "Key".into(),
        public_key: vec![1],
        counter: 0,
        rp_id: "localhost".into(),
        added_at: NOW.into(),
    };
    made.vault
        .add_passkey(passkey.clone(), Some((&[1; 32], &[2; 32])), NOW)
        .unwrap();
    assert!(made.vault.add_passkey(passkey, None, NOW).is_err());
    assert!(Vault::open_with_passkey(dir.path(), "abc", &[2; 32]).is_ok());
    assert!(Vault::open_with_passkey(dir.path(), "abc", &[3; 32]).is_err());
    assert!(Vault::open_with_passkey(dir.path(), "abd", &[2; 32]).is_err());
    assert!(made.vault.remove_passkey("abc").unwrap());
    assert!(Vault::open_with_passkey(dir.path(), "abc", &[2; 32]).is_err());
}
