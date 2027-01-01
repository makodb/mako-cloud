//! Database-wide Mako history and checkpoint limits. These are independent of
//! application change-feed retention and the lock timeout for mutations.
use std::{fmt, num::NonZeroU64};

use serde::{Deserialize, Deserializer};

use crate::{ConfigDiagnostic, ConfigLoader, invalid, parse_u64};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CleanupSettings {
    /// None means an explicit `keep_all`. Zero still protects live readers.
    pub history_window_seconds: Option<u64>,
    pub max_snapshot_age_seconds: NonZeroU64,
    pub checkpoint_bytes: NonZeroU64,
}

impl Default for CleanupSettings {
    fn default() -> Self {
        Self::defaults_for(false)
    }
}

impl CleanupSettings {
    /// Select the Raft threshold as soon as replication is configured,
    /// even when the founder is still the only voter.
    #[must_use]
    pub fn defaults_for(replicated: bool) -> Self {
        Self {
            history_window_seconds: Some(600),
            max_snapshot_age_seconds: NonZeroU64::new(600).unwrap(),
            checkpoint_bytes: NonZeroU64::new(if replicated { 256 << 20 } else { 2 << 30 })
                .unwrap(),
        }
    }
}

impl fmt::Display for CleanupSettings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "history_window_seconds=")?;
        match self.history_window_seconds {
            Some(seconds) => write!(f, "{seconds}")?,
            None => f.write_str("keep_all")?,
        }
        write!(
            f,
            " max_snapshot_age_seconds={} checkpoint_bytes={}",
            self.max_snapshot_age_seconds, self.checkpoint_bytes
        )
    }
}

// Parse after environment overrides so invalid values, including JSON of the
// wrong type, get a field-addressed error without echoing the input.
pub(super) fn limit<'de, D: Deserializer<'de>>(de: D) -> Result<Option<String>, D::Error> {
    let value = serde_json::Value::deserialize(de)?;
    Ok(Some(match value {
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::String(s) if s == "keep_all" => s,
        _ => String::new(),
    }))
}

#[derive(Debug, Default)]
pub(super) struct CleanupOverrides {
    pub history_window_seconds: Option<String>,
    pub max_snapshot_age_seconds: Option<String>,
    pub checkpoint_bytes: Option<String>,
}

impl CleanupOverrides {
    pub(super) fn configured(&self) -> bool {
        self.history_window_seconds.is_some()
            || self.max_snapshot_age_seconds.is_some()
            || self.checkpoint_bytes.is_some()
    }

    pub(super) fn resolve(
        self,
        loader: &ConfigLoader,
        replicated: bool,
    ) -> Result<CleanupSettings, ConfigDiagnostic> {
        let mut settings = CleanupSettings::defaults_for(replicated);
        let value = |name: &str, field: &str, file| {
            loader
                .utf8(name)
                .map(|env| env.or(file))
                .map_err(|_| invalid(field, "value must be valid UTF-8"))
        };
        let field = "storage.history_window_seconds";
        if let Some(window) = value(
            "MAKO_ROCKSDB_HISTORY_WINDOW_SECONDS",
            field,
            self.history_window_seconds,
        )? {
            settings.history_window_seconds = match window.as_str() {
                "keep_all" => None,
                // Mako represents the window in microseconds.
                _ => Some(parse_u64(&window, field, 0, u64::MAX / 1_000_000)
                    .map_err(|_| invalid(field, "expected keep_all or nonnegative seconds that fit the microsecond clock"))?),
            };
        }
        for (name, field, file, target) in [
            (
                "MAKO_ROCKSDB_MAX_SNAPSHOT_AGE_SECONDS",
                "storage.max_snapshot_age_seconds",
                self.max_snapshot_age_seconds,
                &mut settings.max_snapshot_age_seconds,
            ),
            (
                "MAKO_ROCKSDB_CHECKPOINT_BYTES",
                "storage.checkpoint_bytes",
                self.checkpoint_bytes,
                &mut settings.checkpoint_bytes,
            ),
        ] {
            if let Some(text) = value(name, field, file)? {
                *target = text
                    .parse()
                    .map_err(|_| invalid(field, "must be a positive 64-bit integer"))?;
            }
        }
        Ok(settings)
    }
}

impl ConfigLoader {
    /// Telemetry has no service overlay. Its only replication source is the
    /// Raft file, which the service reads and validates before opening.
    pub fn rocksdb_cleanup(&self) -> Result<CleanupSettings, ConfigDiagnostic> {
        CleanupOverrides::default()
            .resolve(self, self.environment.contains_key("MAKO_RAFT_CONFIG_FILE"))
    }
}
