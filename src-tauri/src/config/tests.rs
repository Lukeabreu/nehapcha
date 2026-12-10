use std::{fs, path::Path};

use tempfile::tempdir;

use super::{
    legacy::import_legacy,
    model::{AppConfig, CaptureMode, Locale},
    store::{load_or_default, save_atomic},
};

#[test]
fn missing_file_creates_documented_defaults() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("config.toml");

    let loaded = load_or_default(&path).unwrap();

    assert_eq!(loaded.config.capture.interval_ms, 500);
    assert_eq!(loaded.config.capture.mode, CaptureMode::Screen);
    assert_eq!(loaded.config.mobile.stream_fps, 15);
    assert_eq!(loaded.config.r#macro.hotkey, "F10");
    assert_eq!(loaded.config.audio.volume, 100);
    assert_eq!(loaded.config.audio.repeat_seconds, 10);
    assert_eq!(loaded.config.notifications.push_server, "https://ntfy.sh");
    assert!(!loaded.config.notifications.push_enabled);
    assert_eq!(loaded.config.locale, Locale::PtBr);
    assert!(path.exists());
}

#[test]
fn invalid_values_fall_back_individually_with_warnings() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("config.toml");
    fs::write(
        &path,
        "interval_ms = 49\nstream_fps = 31\nvolume = 101\nmacro_hotkey = \"not a key\"\n",
    )
    .unwrap();

    let loaded = load_or_default(&path).unwrap();

    assert_eq!(loaded.config.capture.interval_ms, 500);
    assert_eq!(loaded.config.mobile.stream_fps, 15);
    assert_eq!(loaded.config.audio.volume, 100);
    assert_eq!(loaded.config.r#macro.hotkey, "F10");
    assert_eq!(loaded.warnings.len(), 4);
}

#[test]
fn zero_stream_fps_preserves_legacy_detection_rate_mode() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("config.toml");
    fs::write(&path, "stream_fps = 0\n").unwrap();

    let loaded = load_or_default(&path).unwrap();

    assert_eq!(loaded.config.mobile.stream_fps, 0);
    assert!(loaded.warnings.is_empty());
}

#[test]
fn malformed_toml_preserves_the_original_file() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("config.toml");
    fs::write(&path, "interval_ms = [invalid").unwrap();

    assert!(load_or_default(&path).is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), "interval_ms = [invalid");
}

#[test]
fn atomic_save_replaces_config_without_leaving_temporary_files() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("config.toml");
    fs::write(&path, "interval_ms = 500\n").unwrap();
    let mut config = AppConfig::default();
    config.capture.interval_ms = 250;

    save_atomic(&path, &config).unwrap();

    let loaded = load_or_default(&path).unwrap();
    assert_eq!(loaded.config.capture.interval_ms, 250);
    assert!(!path.with_file_name("config.toml.tmp").exists());
}

#[test]
fn legacy_import_copies_only_supported_data_without_touching_source() {
    let destination = tempdir().unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/legacy");
    let original_config = fs::read(source.join("config.toml")).unwrap();
    let original_devices = fs::read(source.join("paired_devices.json")).unwrap();

    let report = import_legacy(&source, destination.path()).unwrap();

    let imported = load_or_default(&destination.path().join("config.toml")).unwrap();
    assert_eq!(imported.config.capture.interval_ms, 250);
    assert_eq!(imported.config.capture.mode, CaptureMode::Window);
    assert_eq!(imported.config.mobile.stream_fps, 12);
    assert_eq!(imported.config.r#macro.hotkey, "f13");
    assert_eq!(imported.config.audio.repeat_seconds, 5);
    assert!(imported.config.notifications.push_enabled);
    assert_eq!(
        fs::read(destination.path().join("paired_devices.json")).unwrap(),
        original_devices
    );
    assert_eq!(
        fs::read(destination.path().join("assets/alert.wav")).unwrap(),
        b"test-alert-placeholder\n"
    );
    assert!(!destination.path().join("profiles").exists());
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.field == "profiles")
    );
    assert_eq!(
        fs::read(source.join("config.toml")).unwrap(),
        original_config
    );
}

#[test]
fn legacy_import_refuses_to_write_into_its_source() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/legacy");

    assert!(import_legacy(&source, &source).is_err());
}
