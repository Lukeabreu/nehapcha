use std::{
    fmt, fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use reqwest::Url;
use serde::{Deserialize, Serialize};

use super::ntfy::parse_server;

const FILE_VERSION: u32 = 1;
const MAX_CHANNELS: usize = 16;
const MAX_NAME_CHARS: usize = 64;
const TOPIC_PREFIX: &str = "neha-";

#[derive(Clone, PartialEq, Eq)]
pub struct NtfyChannel {
    pub id: String,
    pub name: String,
    /// `scheme://host[:port]`, normalised.
    pub server: String,
    pub enabled: bool,
    topic: String,
}

impl NtfyChannel {
    /// The private topic. Only the sender and the subscribe link need it.
    pub(crate) fn topic(&self) -> &str {
        &self.topic
    }

    /// `neha-1a2b…9f0e`: enough to tell channels apart, not enough to subscribe.
    pub fn masked_topic(&self) -> String {
        mask_topic(&self.topic)
    }

    pub fn summary(&self) -> NtfyChannelSummary {
        NtfyChannelSummary {
            id: self.id.clone(),
            name: self.name.clone(),
            server: self.server.clone(),
            enabled: self.enabled,
            masked_topic: self.masked_topic(),
        }
    }
}

impl fmt::Debug for NtfyChannel {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NtfyChannel")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("server", &self.server)
            .field("enabled", &self.enabled)
            .field("topic", &self.masked_topic())
            .finish()
    }
}

/// What the UI may show: the topic is masked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NtfyChannelSummary {
    pub id: String,
    pub name: String,
    pub server: String,
    pub enabled: bool,
    pub masked_topic: String,
}

#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TelegramSettings {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub chat_id: Option<String>,
}

impl fmt::Debug for TelegramSettings {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TelegramSettings")
            .field("enabled", &self.enabled)
            .field("chat_id", &self.chat_id.as_ref().map(|_| "<set>"))
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WhatsappSettings {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub recipient: Option<String>,
}

impl fmt::Debug for WhatsappSettings {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WhatsappSettings")
            .field("enabled", &self.enabled)
            .field("recipient", &self.recipient.as_ref().map(|_| "<set>"))
            .finish()
    }
}

#[derive(Serialize, Deserialize)]
struct ChannelRecord {
    id: String,
    name: String,
    server: String,
    topic: String,
    #[serde(default = "enabled_by_default")]
    enabled: bool,
}

fn enabled_by_default() -> bool {
    true
}

#[derive(Serialize, Deserialize)]
struct FileRecord {
    version: u32,
    #[serde(default)]
    ntfy: Vec<ChannelRecord>,
    #[serde(default)]
    telegram: TelegramSettings,
    #[serde(default)]
    whatsapp: WhatsappSettings,
}

/// The ntfy channels created on the desktop, plus the non-secret settings of the other
/// channels, in `notification_channels.json`. Tokens live in the secret store, never here.
#[derive(Debug, Clone)]
pub struct NtfyChannels {
    path: PathBuf,
    channels: Vec<NtfyChannel>,
    telegram: TelegramSettings,
    whatsapp: WhatsappSettings,
}

impl NtfyChannels {
    /// A missing file starts empty. A file that cannot be read as channels is left untouched and
    /// reported as `InvalidData`.
    pub fn load(path: &Path) -> io::Result<Self> {
        let store = match fs::read(path) {
            Ok(bytes) => Self::from_json(path, &bytes)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Self::empty(path),
            Err(error) => return Err(error),
        };
        store.save_atomic()?;
        Ok(store)
    }

    fn empty(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            channels: Vec::new(),
            telegram: TelegramSettings::default(),
            whatsapp: WhatsappSettings::default(),
        }
    }

    fn from_json(path: &Path, bytes: &[u8]) -> io::Result<Self> {
        let record: FileRecord = serde_json::from_slice(bytes)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        if record.version != FILE_VERSION {
            return Err(invalid_data(
                "notification channels file has an unknown version",
            ));
        }
        if record.ntfy.len() > MAX_CHANNELS {
            return Err(invalid_data(
                "notification channels file has too many channels",
            ));
        }
        let mut channels: Vec<NtfyChannel> = Vec::with_capacity(record.ntfy.len());
        for channel in record.ntfy {
            if channel.id.is_empty() || channels.iter().any(|known| known.id == channel.id) {
                return Err(invalid_data("notification channels file has an invalid id"));
            }
            if !valid_topic(&channel.topic) {
                return Err(invalid_data(
                    "notification channels file has an invalid topic",
                ));
            }
            let name = valid_name(&channel.name)?;
            let server = channel_server(&channel.server)?;
            channels.push(NtfyChannel {
                id: channel.id,
                name,
                server,
                enabled: channel.enabled,
                topic: channel.topic,
            });
        }
        Ok(Self {
            path: path.to_path_buf(),
            channels,
            telegram: normalise_telegram(record.telegram),
            whatsapp: normalise_whatsapp(record.whatsapp),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn list(&self) -> &[NtfyChannel] {
        &self.channels
    }

    pub fn create(&mut self, name: &str, server: &str) -> io::Result<NtfyChannel> {
        let name = valid_name(name)?;
        let server = channel_server(server)?;
        if self.channels.len() >= MAX_CHANNELS {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "too many notification channels",
            ));
        }
        let channel = NtfyChannel {
            id: format!("ch-{}", hex::encode(rand::random::<[u8; 8]>())),
            name,
            server,
            enabled: true,
            topic: new_topic(),
        };
        self.commit(|store| {
            store.channels.push(channel.clone());
            Ok(())
        })?;
        Ok(channel)
    }

    /// Replaces the topic with a new one, which also cuts off everyone subscribed to the old one.
    pub fn rotate(&mut self, id: &str) -> io::Result<NtfyChannel> {
        self.commit(|store| {
            let channel = store.find_mut(id)?;
            channel.topic = new_topic();
            Ok(channel.clone())
        })
    }

    pub fn remove(&mut self, id: &str) -> io::Result<()> {
        self.commit(|store| {
            let index = store.position(id)?;
            store.channels.remove(index);
            Ok(())
        })
    }

    pub fn set_enabled(&mut self, id: &str, enabled: bool) -> io::Result<()> {
        self.commit(|store| {
            store.find_mut(id)?.enabled = enabled;
            Ok(())
        })
    }

    /// `ntfy://<host>[:port]/<topic>`, with `?secure=false` for an `http` server. It is both the
    /// text to copy and the content of the QR code.
    pub fn subscribe_url(&self, id: &str) -> io::Result<String> {
        let channel = &self.channels[self.position(id)?];
        let url = Url::parse(&channel.server)
            .map_err(|_| invalid_data("notification channel has an invalid server"))?;
        let host = url
            .host_str()
            .ok_or_else(|| invalid_data("notification channel has an invalid server"))?;
        let port = url
            .port()
            .map(|port| format!(":{port}"))
            .unwrap_or_default();
        let secure = if url.scheme() == "http" {
            "?secure=false"
        } else {
            ""
        };
        Ok(format!("ntfy://{host}{port}/{}{secure}", channel.topic))
    }

    pub fn telegram(&self) -> &TelegramSettings {
        &self.telegram
    }

    pub fn set_telegram(&mut self, settings: TelegramSettings) -> io::Result<()> {
        let settings = normalise_telegram(settings);
        self.commit(|store| {
            store.telegram = settings;
            Ok(())
        })
    }

    pub fn whatsapp(&self) -> &WhatsappSettings {
        &self.whatsapp
    }

    pub fn set_whatsapp(&mut self, settings: WhatsappSettings) -> io::Result<()> {
        let settings = normalise_whatsapp(settings);
        self.commit(|store| {
            store.whatsapp = settings;
            Ok(())
        })
    }

    fn position(&self, id: &str) -> io::Result<usize> {
        self.channels
            .iter()
            .position(|channel| channel.id == id)
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "notification channel not found")
            })
    }

    fn find_mut(&mut self, id: &str) -> io::Result<&mut NtfyChannel> {
        let index = self.position(id)?;
        Ok(&mut self.channels[index])
    }

    /// Applies the change and writes it; if either fails, memory goes back to what it was so it
    /// never disagrees with the file.
    fn commit<T>(&mut self, change: impl FnOnce(&mut Self) -> io::Result<T>) -> io::Result<T> {
        let previous = self.clone();
        let result = change(self).and_then(|value| self.save_atomic().map(|()| value));
        if result.is_err() {
            *self = previous;
        }
        result
    }

    pub fn save_atomic(&self) -> io::Result<()> {
        let record = FileRecord {
            version: FILE_VERSION,
            ntfy: self
                .channels
                .iter()
                .map(|channel| ChannelRecord {
                    id: channel.id.clone(),
                    name: channel.name.clone(),
                    server: channel.server.clone(),
                    topic: channel.topic.clone(),
                    enabled: channel.enabled,
                })
                .collect(),
            telegram: self.telegram.clone(),
            whatsapp: self.whatsapp.clone(),
        };
        let bytes = serde_json::to_vec_pretty(&record)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        if let Some(parent) = self.path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let file_name = self
            .path
            .file_name()
            .map(|name| format!("{}.tmp", name.to_string_lossy()))
            .unwrap_or_else(|| "notification_channels.json.tmp".to_owned());
        let temporary = self.path.with_file_name(file_name);
        let result = (|| {
            let mut options = fs::OpenOptions::new();
            options.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&temporary)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                file.set_permissions(fs::Permissions::from_mode(0o600))?;
            }
            file.write_all(&bytes)?;
            file.sync_all()?;
            replace_file(&temporary, &self.path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result
    }
}

fn new_topic() -> String {
    format!("{TOPIC_PREFIX}{}", hex::encode(rand::random::<[u8; 16]>()))
}

fn mask_topic(topic: &str) -> String {
    match topic.strip_prefix(TOPIC_PREFIX) {
        Some(token) if token.len() >= 8 && token.is_ascii() => format!(
            "{TOPIC_PREFIX}{}…{}",
            &token[..4],
            &token[token.len() - 4..]
        ),
        _ => "…".to_owned(),
    }
}

fn valid_topic(value: &str) -> bool {
    value.len() == TOPIC_PREFIX.len() + 32
        && value.starts_with(TOPIC_PREFIX)
        && value[TOPIC_PREFIX.len()..]
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn valid_name(value: &str) -> io::Result<String> {
    let name = value.trim();
    if name.is_empty()
        || name.chars().count() > MAX_NAME_CHARS
        || name.chars().any(char::is_control)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "notification channel name must be 1 to 64 characters",
        ));
    }
    Ok(name.to_owned())
}

/// The `ntfy://` link has no room for a path prefix, so a server with one is refused.
fn channel_server(value: &str) -> io::Result<String> {
    let (_, url) = parse_server(value)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error.message().to_owned()))?;
    if url.path() != "/" {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "ntfy server address must not have a path",
        ));
    }
    Ok(url.origin().ascii_serialization())
}

fn normalise_telegram(settings: TelegramSettings) -> TelegramSettings {
    TelegramSettings {
        enabled: settings.enabled,
        chat_id: non_blank(settings.chat_id),
    }
}

fn normalise_whatsapp(settings: WhatsappSettings) -> WhatsappSettings {
    WhatsappSettings {
        enabled: settings.enabled,
        recipient: non_blank(settings.recipient),
    }
}

fn non_blank(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn invalid_data(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(not(windows))]
fn replace_file(source: &Path, destination: &Path) -> io::Result<()> {
    fs::rename(source, destination)
}

#[cfg(windows)]
fn replace_file(source: &Path, destination: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        Win32::Storage::FileSystem::{
            MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
        },
        core::PCWSTR,
    };

    let source: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    let destination: Vec<u16> = destination
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    unsafe {
        MoveFileExW(
            PCWSTR(source.as_ptr()),
            PCWSTR(destination.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
        .map_err(|err| io::Error::from_raw_os_error(err.code().0))
    }
}
