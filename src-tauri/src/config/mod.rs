pub mod legacy;
pub mod model;
pub mod store;

pub use legacy::{ImportReport, import_legacy};
pub use model::{
    AppConfig, AudioConfig, CaptureConfig, CaptureMode, ConfigError, ConfigWarning,
    InputBackendKind, InputConfig, Locale, MacroConfig, MobileConfig, NotificationConfig,
};
pub use store::{ConfigLoad, load_or_default, save_atomic};

#[cfg(test)]
mod tests;
