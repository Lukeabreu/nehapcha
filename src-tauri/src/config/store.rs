use std::{
    fs,
    io::Write,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

use super::model::{
    AppConfig, AudioConfig, CaptureConfig, CaptureMode, ConfigError, ConfigWarning,
    InputBackendKind, InputConfig, Locale, MAX_MONITOR_NAME_CHARS, MAX_STREAM_FPS, MAX_VOLUME,
    MIN_INTERVAL_MS, MIN_STREAM_FPS, MacroConfig, MobileConfig, NotificationConfig,
    is_valid_hotkey, is_valid_push_server,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigLoad {
    pub config: AppConfig,
    pub warnings: Vec<ConfigWarning>,
}

pub fn load_or_default(path: &Path) -> Result<ConfigLoad, ConfigError> {
    if !path.exists() {
        let config = AppConfig::default();
        save_atomic(path, &config)?;
        return Ok(ConfigLoad {
            config,
            warnings: Vec::new(),
        });
    }

    let content = fs::read_to_string(path)?;
    let table: toml::Table = toml::from_str(&content)?;
    Ok(parse_config_table(&table))
}

pub fn save_atomic(path: &Path, config: &AppConfig) -> Result<(), ConfigError> {
    let serialized = toml::to_string_pretty(config)?;
    write_bytes_atomic(path, serialized.as_bytes())
}

pub(crate) fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<(), ConfigError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    static NEXT_TMP: AtomicU64 = AtomicU64::new(0);
    let file_name = format!(
        "{}.{}.{}.tmp",
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "config.toml".to_owned()),
        std::process::id(),
        NEXT_TMP.fetch_add(1, Ordering::Relaxed)
    );
    let tmp_path = path.with_file_name(file_name);

    let write_result = (|| {
        let mut file = fs::File::create(&tmp_path)?;
        file.write_all(bytes)?;
        file.sync_all()
    })();
    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(ConfigError::Io(err));
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(ConfigError::Io(err));
    }

    Ok(())
}

pub(crate) fn parse_config_table(table: &toml::Table) -> ConfigLoad {
    let mut warnings = Vec::new();

    let interval_ms = resolve_field(
        table,
        Some("capture"),
        "interval_ms",
        &["interval_ms"],
        500,
        |value| parse_integer(value, MIN_INTERVAL_MS, None, "interval_ms"),
        &mut warnings,
    );

    let mode = resolve_field(
        table,
        Some("capture"),
        "mode",
        &["capture"],
        CaptureMode::Screen,
        |value| {
            let raw = value
                .as_str()
                .ok_or_else(|| "capture mode must be a string".to_owned())?;
            match raw.to_ascii_lowercase().as_str() {
                "screen" => Ok(CaptureMode::Screen),
                "window" => Ok(CaptureMode::Window),
                _ => Err(format!("unsupported capture mode '{raw}'")),
            }
        },
        &mut warnings,
    );

    let window_title = resolve_field(
        table,
        Some("capture"),
        "window_title",
        &["window_title"],
        String::new(),
        |value| {
            let raw = value
                .as_str()
                .ok_or_else(|| "window_title must be a string".to_owned())?;
            if raw.contains('\0') {
                Err("window_title contains a NUL byte".to_owned())
            } else {
                Ok(raw.to_owned())
            }
        },
        &mut warnings,
    );

    let monitor = resolve_field(
        table,
        Some("capture"),
        "monitor",
        &[],
        None,
        |value| {
            let raw = value
                .as_str()
                .ok_or_else(|| "monitor must be a string".to_owned())?;
            if raw.trim().is_empty()
                || raw.contains('\0')
                || raw.chars().count() > MAX_MONITOR_NAME_CHARS
            {
                Err("monitor must be a monitor name".to_owned())
            } else {
                Ok(Some(raw.to_owned()))
            }
        },
        &mut warnings,
    );

    let sound_enabled = resolve_field(
        table,
        Some("audio"),
        "enabled",
        &["sound_enabled"],
        true,
        |value| {
            value
                .as_bool()
                .ok_or_else(|| "audio enabled must be a boolean".to_owned())
        },
        &mut warnings,
    );

    let volume = resolve_field(
        table,
        Some("audio"),
        "volume",
        &["volume"],
        100,
        |value| parse_u32(value, 0, MAX_VOLUME, "volume"),
        &mut warnings,
    );

    let repeat_seconds = resolve_field(
        table,
        Some("audio"),
        "repeat_seconds",
        &["repeat_seconds", "sound_repeat_s"],
        10,
        |value| parse_integer(value, 0, None, "repeat_seconds"),
        &mut warnings,
    );

    let sound_file = resolve_field(
        table,
        Some("audio"),
        "sound_file",
        &["sound_file"],
        None,
        |value| {
            let raw = value
                .as_str()
                .ok_or_else(|| "sound_file must be a string".to_owned())?;
            if raw.trim().is_empty() || raw.contains('\0') {
                Err("sound_file must be a non-empty path without NUL bytes".to_owned())
            } else {
                Ok(Some(raw.to_owned()))
            }
        },
        &mut warnings,
    );

    let hotkey = resolve_field(
        table,
        Some("macro"),
        "hotkey",
        &["macro_hotkey"],
        "F10".to_owned(),
        |value| {
            let raw = value
                .as_str()
                .ok_or_else(|| "macro hotkey must be a string".to_owned())?;
            if is_valid_hotkey(raw) {
                Ok(raw.to_owned())
            } else {
                Err(format!("invalid macro hotkey '{raw}'"))
            }
        },
        &mut warnings,
    );

    let stream_fps = resolve_field(
        table,
        Some("mobile"),
        "stream_fps",
        &["stream_fps"],
        15,
        |value| parse_u32(value, MIN_STREAM_FPS, MAX_STREAM_FPS, "stream_fps"),
        &mut warnings,
    );

    let interactive = resolve_field(
        table,
        Some("mobile"),
        "interactive",
        &["interactive_view"],
        false,
        |value| {
            value
                .as_bool()
                .ok_or_else(|| "interactive must be a boolean".to_owned())
        },
        &mut warnings,
    );

    let input_backend = resolve_field(
        table,
        Some("input"),
        "backend",
        &[],
        InputBackendKind::SendInput,
        |value| {
            let raw = value
                .as_str()
                .ok_or_else(|| "input backend must be a string".to_owned())?;
            match raw.to_ascii_lowercase().as_str() {
                "sendinput" => Ok(InputBackendKind::SendInput),
                "viiper" => Ok(InputBackendKind::Viiper),
                _ => Err(format!("unsupported input backend '{raw}'")),
            }
        },
        &mut warnings,
    );

    let push_enabled = resolve_field(
        table,
        Some("notifications"),
        "push_enabled",
        &["push_enabled"],
        false,
        |value| {
            value
                .as_bool()
                .ok_or_else(|| "push_enabled must be a boolean".to_owned())
        },
        &mut warnings,
    );

    let push_server = resolve_field(
        table,
        Some("notifications"),
        "push_server",
        &["push_server"],
        "https://ntfy.sh".to_owned(),
        |value| {
            let raw = value
                .as_str()
                .ok_or_else(|| "push_server must be a string".to_owned())?;
            if is_valid_push_server(raw) {
                Ok(raw.to_owned())
            } else {
                Err(format!("invalid push_server '{raw}'"))
            }
        },
        &mut warnings,
    );

    let locale = resolve_field(
        table,
        None,
        "locale",
        &[],
        Locale::PtBr,
        |value| {
            let raw = value
                .as_str()
                .ok_or_else(|| "locale must be a string".to_owned())?;
            match raw {
                "pt-BR" => Ok(Locale::PtBr),
                "en" => Ok(Locale::En),
                _ => Err(format!("unsupported locale '{raw}'")),
            }
        },
        &mut warnings,
    );

    ConfigLoad {
        config: AppConfig {
            capture: CaptureConfig {
                interval_ms,
                mode,
                window_title,
                monitor,
            },
            audio: AudioConfig {
                enabled: sound_enabled,
                volume,
                repeat_seconds,
                sound_file,
            },
            r#macro: MacroConfig { hotkey },
            mobile: MobileConfig {
                stream_fps,
                interactive,
            },
            input: InputConfig {
                backend: input_backend,
            },
            notifications: NotificationConfig {
                push_enabled,
                push_server,
            },
            locale,
        },
        warnings,
    }
}

fn get_field<'a>(
    table: &'a toml::Table,
    section: Option<&str>,
    key: &'a str,
    flat_keys: &'a [&'a str],
) -> Option<(&'a str, &'a toml::Value)> {
    if let Some(section) = section
        && let Some(value) = table
            .get(section)
            .and_then(toml::Value::as_table)
            .and_then(|nested| nested.get(key))
    {
        return Some((key, value));
    }

    if let Some(value) = table.get(key) {
        return Some((key, value));
    }

    for alias in flat_keys {
        if let Some(value) = table.get(*alias) {
            return Some((*alias, value));
        }
    }

    None
}

fn resolve_field<T>(
    table: &toml::Table,
    section: Option<&str>,
    key: &str,
    flat_keys: &[&str],
    default: T,
    parse: impl FnOnce(&toml::Value) -> Result<T, String>,
    warnings: &mut Vec<ConfigWarning>,
) -> T {
    match get_field(table, section, key, flat_keys) {
        None => default,
        Some((field, value)) => match parse(value) {
            Ok(parsed) => parsed,
            Err(message) => {
                warnings.push(ConfigWarning::new(field, message));
                default
            }
        },
    }
}

fn parse_integer(
    value: &toml::Value,
    min: u64,
    max: Option<u64>,
    label: &str,
) -> Result<u64, String> {
    let raw = value
        .as_integer()
        .ok_or_else(|| format!("{label} must be an integer"))?;
    let parsed = u64::try_from(raw).map_err(|_| format!("{label} must be non-negative"))?;
    if parsed < min || max.is_some_and(|limit| parsed > limit) {
        return Err(match max {
            Some(limit) => format!("{label} must be between {min} and {limit}"),
            None => format!("{label} must be at least {min}"),
        });
    }
    Ok(parsed)
}

fn parse_u32(value: &toml::Value, min: u32, max: u32, label: &str) -> Result<u32, String> {
    let parsed = parse_integer(value, u64::from(min), Some(u64::from(max)), label)?;
    u32::try_from(parsed).map_err(|_| format!("{label} is too large"))
}
