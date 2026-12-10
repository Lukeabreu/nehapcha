use std::fmt;

use crate::macro_engine::model::MacroState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayStatus {
    StreamOff,
    Stale,
    MacroOff,
    NotFocused,
    Unauthorized,
}

impl RelayStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::StreamOff => "stream_off",
            Self::Stale => "stale",
            Self::MacroOff => "macro_off",
            Self::NotFocused => "not_focused",
            Self::Unauthorized => "unauthorized",
        }
    }
}

impl fmt::Display for RelayStatus {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy)]
pub struct RelayGuard {
    session_id: u64,
    frame_id: u64,
    placed_since: u64,
    macro_state: MacroState,
    stream_on: bool,
    foreground: bool,
}

impl RelayGuard {
    pub fn new(
        session_id: u64,
        frame_id: u64,
        macro_state: MacroState,
        stream_on: bool,
        foreground: bool,
    ) -> Self {
        Self {
            session_id,
            frame_id,
            placed_since: frame_id,
            macro_state,
            stream_on,
            foreground,
        }
    }

    pub fn with_placed_since(mut self, placed_since: u64) -> Self {
        self.placed_since = placed_since;
        self
    }

    pub fn validate(&self, session_id: u64, frame_id: u64) -> Result<(), RelayStatus> {
        if !self.stream_on {
            return Err(RelayStatus::StreamOff);
        }
        if self.session_id == 0
            || self.frame_id == 0
            || self.session_id != session_id
            || frame_id < self.placed_since
            || frame_id > self.frame_id
        {
            return Err(RelayStatus::Stale);
        }
        if !matches!(self.macro_state, MacroState::Stopped | MacroState::Paused) {
            return Err(RelayStatus::MacroOff);
        }
        if !self.foreground {
            return Err(RelayStatus::NotFocused);
        }
        Ok(())
    }
}
