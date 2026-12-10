use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::{
    model::{AppConfig, ConfigError, ConfigWarning},
    store::{ConfigLoad, parse_config_table, save_atomic, write_bytes_atomic},
};

const SUPPORTED_LEGACY_KEYS: &[&str] = &[
    "interval_ms",
    "capture",
    "window_title",
    "stream_fps",
    "interactive_view",
    "macro_hotkey",
    "sound_file",
    "sound_repeat_s",
    "repeat_seconds",
    "push_enabled",
    "push_server",
    "locale",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportReport {
    pub warnings: Vec<ConfigWarning>,
}

pub fn installed_source_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|base| base.join("Programs").join("Neha Captcha"))
}

pub fn default_destination_dir() -> Option<PathBuf> {
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return Some(PathBuf::from(appdata).join("Nehapcha"));
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|home| home.join(".config").join("Nehapcha"))
}

pub fn import_legacy(source: &Path, destination: &Path) -> Result<ImportReport, ConfigError> {
    let source_canonical = source.canonicalize().map_err(|err| {
        if err.kind() == io::ErrorKind::NotFound {
            ConfigError::SourceNotFound(source.to_path_buf())
        } else {
            ConfigError::Io(err)
        }
    })?;

    if !source_canonical.is_dir() {
        return Err(ConfigError::SourceNotDirectory(source_canonical));
    }

    let destination_canonical = resolve_destination(destination)?;
    if destination_canonical == source_canonical
        || destination_canonical.starts_with(&source_canonical)
    {
        return Err(ConfigError::DestinationOverlapsSource {
            source: source_canonical,
            destination: destination_canonical,
        });
    }

    // A broken legacy config.toml must not stop the pairings from coming across.
    let mut loaded = read_legacy_config(&source_canonical).unwrap_or_else(|_| ConfigLoad {
        config: AppConfig::default(),
        warnings: vec![ConfigWarning::new(
            "config.toml",
            "legacy config.toml could not be read; imported defaults",
        )],
    });
    import_paired_devices(&source_canonical, destination, &mut loaded.warnings)?;
    import_sound(&source_canonical, destination, &mut loaded)?;
    save_atomic(&destination.join("config.toml"), &loaded.config)?;

    Ok(ImportReport {
        warnings: loaded.warnings,
    })
}

fn read_legacy_config(source: &Path) -> Result<ConfigLoad, ConfigError> {
    let config_path = source.join("config.toml");
    if !config_path.is_file() {
        return Ok(ConfigLoad {
            config: AppConfig::default(),
            warnings: vec![ConfigWarning::new(
                "config.toml",
                "legacy config.toml not found; imported defaults",
            )],
        });
    }

    let content = fs::read_to_string(&config_path)?;
    let table: toml::Table = toml::from_str(&content)?;
    let mut loaded = parse_config_table(&table);

    for key in table.keys() {
        if !SUPPORTED_LEGACY_KEYS.contains(&key.as_str()) {
            loaded.warnings.push(ConfigWarning::new(
                key,
                format!("unsupported legacy field '{key}' was not imported"),
            ));
        }
    }

    Ok(loaded)
}

fn import_paired_devices(
    source: &Path,
    destination: &Path,
    warnings: &mut Vec<ConfigWarning>,
) -> Result<(), ConfigError> {
    let source_devices = source.join("paired_devices.json");
    if !source_devices.is_file() {
        warnings.push(ConfigWarning::new(
            "paired_devices.json",
            "legacy paired_devices.json not found",
        ));
        return Ok(());
    }

    let target = destination.join("paired_devices.json");
    if target.exists() {
        warnings.push(ConfigWarning::new(
            "paired_devices.json",
            "paired devices already exist here; the legacy file was not copied over them",
        ));
        return Ok(());
    }
    let bytes = fs::read(&source_devices)?;
    write_bytes_atomic(&target, &bytes)
}

fn import_sound(
    source: &Path,
    destination: &Path,
    loaded: &mut ConfigLoad,
) -> Result<(), ConfigError> {
    let Some(configured) = loaded.config.audio.sound_file.take() else {
        return Ok(());
    };

    let Some(file_name) = Path::new(&configured)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
    else {
        loaded.warnings.push(ConfigWarning::new(
            "sound_file",
            format!("invalid legacy sound_file '{configured}' was ignored"),
        ));
        return Ok(());
    };

    let direct = source.join(&file_name);
    let candidate = if direct.is_file() {
        direct
    } else {
        source.join(&configured)
    };

    let source_sound = candidate
        .canonicalize()
        .ok()
        .filter(|path| path.starts_with(source) && path.is_file());

    let Some(source_sound) = source_sound else {
        loaded.warnings.push(ConfigWarning::new(
            "sound_file",
            format!("legacy sound file '{configured}' was not found; using built-in alert"),
        ));
        return Ok(());
    };

    let relative = format!("assets/{file_name}");
    let bytes = fs::read(&source_sound)?;
    write_bytes_atomic(&destination.join(&relative), &bytes)?;
    loaded.config.audio.sound_file = Some(relative);
    Ok(())
}

fn resolve_destination(path: &Path) -> Result<PathBuf, ConfigError> {
    if path.exists() {
        return Ok(path.canonicalize()?);
    }

    let mut pending = Vec::<OsString>::new();
    let mut current = path;
    while !current.exists() {
        if let Some(name) = current.file_name() {
            pending.push(name.to_os_string());
        }
        match current.parent() {
            Some(parent) if parent != current => current = parent,
            _ => break,
        }
    }

    let mut resolved = if current.exists() {
        current.canonicalize()?
    } else {
        std::env::current_dir()?
    };
    for component in pending.iter().rev() {
        resolved.push(component);
    }
    Ok(resolved)
}
