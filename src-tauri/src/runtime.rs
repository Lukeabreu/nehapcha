use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeStatus {
    pub version: String,
    pub platform: String,
}

impl RuntimeStatus {
    pub fn current() -> Self {
        Self {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            platform: std::env::consts::OS.to_owned(),
        }
    }
}

#[tauri::command]
pub fn get_runtime_status() -> RuntimeStatus {
    RuntimeStatus::current()
}

#[cfg(test)]
mod tests {
    use super::RuntimeStatus;

    #[test]
    fn current_reports_build_identity() {
        let status = RuntimeStatus::current();
        assert_eq!(status.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(status.platform, std::env::consts::OS);
    }
}
