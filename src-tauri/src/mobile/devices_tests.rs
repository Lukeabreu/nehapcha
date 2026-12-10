use std::fs;

use sha2::{Digest, Sha256};
use tempfile::tempdir;

use super::devices::PairedDevices;

#[test]
fn store_persists_hashes_and_stable_pc_id() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("paired_devices.json");
    let mut store = PairedDevices::load(&path).unwrap();
    store.set_token("phone-1", "long-lived-token").unwrap();

    let raw: serde_json::Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert!(store.pc_id().starts_with("pc-"));
    assert_eq!(raw["pc_id"], store.pc_id());
    assert_eq!(
        raw["devices"]["phone-1"],
        hex::encode(Sha256::digest(b"long-lived-token"))
    );
    assert!(
        !fs::read_to_string(&path)
            .unwrap()
            .contains("long-lived-token")
    );

    let reloaded = PairedDevices::load(&path).unwrap();
    assert_eq!(reloaded.pc_id(), store.pc_id());
    assert!(reloaded.verify("phone-1", "long-lived-token"));
    assert!(!reloaded.verify("phone-1", "other"));
    assert!(!reloaded.verify("phone-2", "long-lived-token"));
}

#[test]
fn each_phone_gets_a_persistent_unique_push_topic() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("paired_devices.json");
    let mut store = PairedDevices::load(&path).unwrap();
    store.set_token("phone-1", "one").unwrap();
    store.set_token("phone-2", "two").unwrap();

    let first = store.enable_push("phone-1").unwrap();
    let second = store.enable_push("phone-2").unwrap();
    assert_ne!(first, second);
    assert!(first.starts_with("neha-"));
    assert_eq!(first.len(), "neha-".len() + 32);
    assert_eq!(store.enable_push("phone-1").unwrap(), first);
    assert_eq!(store.push_topics(), vec![first.clone(), second.clone()]);

    store.disable_push("phone-1").unwrap();
    assert_eq!(store.push_topic("phone-1"), None);
    assert_eq!(store.push_topics(), vec![second]);
    assert_ne!(store.enable_push("phone-1").unwrap(), first);
}

#[test]
fn damaged_topics_are_dropped_without_losing_pairing() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("paired_devices.json");
    let mut store = PairedDevices::load(&path).unwrap();
    store.set_token("phone-1", "auth-token").unwrap();
    let mut raw: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    raw["push_topics"] =
        serde_json::json!({"phone-1": "neha-0123456789abcdef0123456789abcdef/../admin"});
    fs::write(&path, serde_json::to_string(&raw).unwrap()).unwrap();

    let reloaded = PairedDevices::load(&path).unwrap();
    assert!(reloaded.verify("phone-1", "auth-token"));
    assert!(reloaded.push_topics().is_empty());
}

#[test]
fn repairing_forgets_the_previous_push_topic() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("paired_devices.json");
    let mut store = PairedDevices::load(&path).unwrap();
    store.set_token("phone-1", "one").unwrap();
    store.enable_push("phone-1").unwrap();

    store.set_token("phone-1", "two").unwrap();

    assert!(store.push_topics().is_empty());
    assert!(!store.verify("phone-1", "one"));
    assert!(store.verify("phone-1", "two"));
}

#[test]
fn damaged_json_preserves_the_original_file() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("paired_devices.json");
    fs::write(&path, "not json").unwrap();

    assert!(PairedDevices::load(&path).is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), "not json");
}

#[test]
fn failed_persistence_rolls_back_the_in_memory_mutation() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("paired_devices.json");
    let mut store = PairedDevices::load(&path).unwrap();
    store.set_token("phone-1", "original").unwrap();
    fs::rename(&path, directory.path().join("backup.json")).unwrap();
    fs::create_dir(&path).unwrap();

    assert!(store.set_token("phone-1", "replacement").is_err());
    assert!(store.verify("phone-1", "original"));
    assert!(!store.verify("phone-1", "replacement"));
}
