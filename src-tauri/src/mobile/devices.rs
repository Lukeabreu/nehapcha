use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use sha2::{Digest, Sha256};

const MAX_DEVICES: usize = 64;
const TOPIC_PREFIX: &str = "neha-";

#[derive(Debug, Clone)]
pub struct PairedDevices {
    path: PathBuf,
    pc_id: String,
    tokens: BTreeMap<String, String>,
    push_topics: BTreeMap<String, String>,
    /// Device ids, longest paired first; the 64-device limit removes from the front.
    order: Vec<String>,
}

impl PairedDevices {
    pub fn load(path: &Path) -> io::Result<Self> {
        let store = match fs::read(path) {
            Ok(bytes) => Self::from_json(path, &bytes)?,
            Err(err) if err.kind() == io::ErrorKind::NotFound => Self::empty(path),
            Err(err) => return Err(err),
        };
        store.save_atomic()?;
        Ok(store)
    }

    fn empty(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            pc_id: new_pc_id(),
            tokens: BTreeMap::new(),
            push_topics: BTreeMap::new(),
            order: Vec::new(),
        }
    }

    fn from_json(path: &Path, bytes: &[u8]) -> io::Result<Self> {
        let raw = serde_json::from_slice::<serde_json::Value>(bytes)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        let pc_id = raw
            .get("pc_id")
            .and_then(|value| value.as_str())
            .filter(|pc_id| !pc_id.is_empty())
            .ok_or_else(|| invalid_data("paired devices has no valid pc_id"))?;
        let devices = raw
            .get("devices")
            .and_then(|value| value.as_object())
            .ok_or_else(|| invalid_data("paired devices has no valid devices map"))?;

        let mut tokens = BTreeMap::new();
        let mut push_topics = BTreeMap::new();
        for (device_id, value) in devices {
            let token_hash = match value {
                serde_json::Value::String(hash) => Some(hash.as_str()),
                serde_json::Value::Object(device) => {
                    if let Some(topic) = device.get("push_topic").and_then(|value| value.as_str())
                        && valid_topic(topic)
                    {
                        push_topics.insert(device_id.clone(), topic.to_owned());
                    }
                    device.get("token_hash").and_then(|value| value.as_str())
                }
                _ => None,
            };
            let hash = token_hash
                .filter(|hash| valid_hash(hash))
                .ok_or_else(|| invalid_data("paired devices contains an invalid token hash"))?;
            tokens.insert(device_id.clone(), hash.to_owned());
        }

        if let Some(topics) = raw.get("push_topics").and_then(|value| value.as_object()) {
            for (device_id, topic) in topics {
                if tokens.contains_key(device_id)
                    && let Some(topic) = topic.as_str().filter(|topic| valid_topic(topic))
                {
                    push_topics.insert(device_id.clone(), topic.to_owned());
                }
            }
        }
        push_topics.retain(|device_id, _| tokens.contains_key(device_id));

        let mut known: Vec<String> = raw
            .get("pair_order")
            .and_then(|value| value.as_array())
            .into_iter()
            .flatten()
            .filter_map(|value| value.as_str())
            .filter(|device_id| tokens.contains_key(*device_id))
            .map(str::to_owned)
            .collect();
        known.dedup();
        // Devices from a file without an order predate every recorded one.
        let mut order: Vec<String> = tokens
            .keys()
            .filter(|device_id| !known.contains(device_id))
            .cloned()
            .collect();
        order.extend(known);

        Ok(Self {
            path: path.to_path_buf(),
            pc_id: pc_id.to_owned(),
            tokens,
            push_topics,
            order,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn pc_id(&self) -> &str {
        &self.pc_id
    }

    pub fn set_token(&mut self, device_id: &str, token: &str) -> io::Result<()> {
        let previous = self.clone();
        self.tokens.insert(device_id.to_owned(), hash_token(token));
        self.push_topics.remove(device_id);
        self.order.retain(|id| id != device_id);
        self.order.push(device_id.to_owned());
        while self.tokens.len() > MAX_DEVICES {
            let Some(oldest) = self.order.iter().find(|id| *id != device_id).cloned() else {
                break;
            };
            self.order.retain(|id| *id != oldest);
            self.tokens.remove(&oldest);
            self.push_topics.remove(&oldest);
        }
        if let Err(err) = self.save_atomic() {
            *self = previous;
            return Err(err);
        }
        Ok(())
    }

    pub fn pair(&mut self, device_id: &str, token: &str) -> io::Result<()> {
        self.set_token(device_id, token)
    }

    pub fn verify(&self, device_id: &str, token: &str) -> bool {
        self.tokens.get(device_id).is_some_and(|expected| {
            constant_time_eq(expected.as_bytes(), hash_token(token).as_bytes())
        })
    }

    pub fn authenticate(&self, device_id: &str, token: &str) -> bool {
        self.verify(device_id, token)
    }

    pub fn enable_push(&mut self, device_id: &str) -> io::Result<String> {
        if !self.tokens.contains_key(device_id) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "device is not paired",
            ));
        }
        if let Some(topic) = self.push_topics.get(device_id) {
            return Ok(topic.clone());
        }
        let previous = self.clone();
        let topic = format!("{TOPIC_PREFIX}{}", hex::encode(rand::random::<[u8; 16]>()));
        self.push_topics.insert(device_id.to_owned(), topic.clone());
        if let Err(err) = self.save_atomic() {
            *self = previous;
            return Err(err);
        }
        Ok(topic)
    }

    pub fn disable_push(&mut self, device_id: &str) -> io::Result<()> {
        let previous = self.clone();
        if self.push_topics.remove(device_id).is_some()
            && let Err(err) = self.save_atomic()
        {
            *self = previous;
            return Err(err);
        }
        Ok(())
    }

    pub fn push_topic(&self, device_id: &str) -> Option<String> {
        self.push_topics.get(device_id).cloned()
    }

    pub fn push_topics(&self) -> Vec<String> {
        self.push_topics.values().cloned().collect()
    }

    pub fn is_paired(&self, device_id: &str) -> bool {
        self.tokens.contains_key(device_id)
    }

    /// Paired device ids, each with whether it has remote alerts on.
    pub fn devices(&self) -> Vec<(String, bool)> {
        self.tokens
            .keys()
            .map(|device_id| (device_id.clone(), self.push_topics.contains_key(device_id)))
            .collect()
    }

    /// Forgets the device and its push topic; `false` when it was not paired.
    pub fn revoke(&mut self, device_id: &str) -> io::Result<bool> {
        if !self.tokens.contains_key(device_id) {
            return Ok(false);
        }
        let previous = self.clone();
        self.tokens.remove(device_id);
        self.push_topics.remove(device_id);
        self.order.retain(|id| id != device_id);
        if let Err(err) = self.save_atomic() {
            *self = previous;
            return Err(err);
        }
        Ok(true)
    }

    pub fn save_atomic(&self) -> io::Result<()> {
        let body = serde_json::json!({
            "pc_id": self.pc_id,
            "devices": self.tokens,
            "push_topics": self.push_topics,
            "pair_order": self.order,
        });
        let bytes = serde_json::to_vec_pretty(&body)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        if let Some(parent) = self.path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let file_name = self
            .path
            .file_name()
            .map(|name| format!("{}.tmp", name.to_string_lossy()))
            .unwrap_or_else(|| "paired_devices.json.tmp".to_owned());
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

pub fn hash_token(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

fn new_pc_id() -> String {
    format!("pc-{}", hex::encode(rand::random::<[u8; 8]>()))
}

fn invalid_data(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn valid_hash(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn valid_topic(value: &str) -> bool {
    value.len() == TOPIC_PREFIX.len() + 32
        && value.starts_with(TOPIC_PREFIX)
        && value[TOPIC_PREFIX.len()..]
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.iter()
        .zip(right)
        .fold(0_u8, |difference, (a, b)| difference | (a ^ b))
        == 0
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
