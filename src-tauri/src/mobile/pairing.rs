use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};

pub const PAIRING_TTL_S: u64 = 300;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingOffer {
    pub url: String,
    pub pc_id: String,
    pub name: String,
    pub pairing_token: String,
    pub expires_at: u64,
}

impl PairingOffer {
    pub fn new(
        url: impl Into<String>,
        pc_id: impl Into<String>,
        name: impl Into<String>,
        pairing_token: impl Into<String>,
        expires_at: u64,
    ) -> Self {
        Self {
            url: url.into(),
            pc_id: pc_id.into(),
            name: name.into(),
            pairing_token: pairing_token.into(),
            expires_at,
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "v": 1,
            "kind": "neha-captcha-pair",
            "url": self.url,
            "pc_id": self.pc_id,
            "name": self.name,
            "pairing_token": self.pairing_token,
            "expires_at": self.expires_at,
        })
    }

    pub fn is_expired(&self, now_s: u64) -> bool {
        now_s >= self.expires_at
    }
}

pub fn random_token(byte_count: usize) -> String {
    let mut bytes = vec![0_u8; byte_count];
    rand::fill(&mut bytes[..]);
    URL_SAFE_NO_PAD.encode(bytes)
}
