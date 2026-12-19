// SPDX-License-Identifier: GPL-3.0-only
//! What the `backend_memory` event says: how much memory each loaded local
//! backend is using, on the GPU and in RAM.

use serde::{Deserialize, Serialize};

/// The event topic that carries [`BackendMemoryEvent`].
pub const TOPIC: &str = "backend_memory";

/// A `backend_memory` event: every loaded local backend, as it is now. A
/// stage with no model in memory, or with an online one, is left out, so each
/// event replaces the one before it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendMemoryEvent {
    pub backends: Vec<BackendMemory>,
}

/// One loaded backend's memory. The two are separate, and never add up to a
/// total: the model is in one or the other, by the device it is loaded on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendMemory {
    /// `stt` or `tts`.
    pub feature: String,
    /// The stage's number within its feature.
    pub stage: u32,
    /// The backend's source.
    pub source: String,
    /// The model it has loaded.
    pub model: String,
    /// The GPU memory its process holds, in bytes: 0 when it holds none.
    /// Absent when the system can't say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_bytes: Option<u64>,
    /// The RAM its process holds for itself, in bytes. Absent when the
    /// system can't say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ram_bytes: Option<u64>,
}

/// An amount of memory as a client shows it, so the daemon says only what
/// changes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Amount {
    /// In GiB, with one decimal: `6.1`.
    Gib(String),
    /// Under 0.1 GiB, in MiB, to the nearest ten.
    Mib(u64),
}

impl Amount {
    /// `bytes` as it is shown.
    #[must_use]
    pub fn of(bytes: u64) -> Self {
        const MIB: u64 = 1 << 20;
        if bytes < (1 << 30) / 10 {
            Self::Mib((bytes + 5 * MIB) / (10 * MIB) * 10)
        } else {
            Self::Gib(gib(bytes))
        }
    }

    /// Whether it is so little that it shows as none.
    #[must_use]
    pub fn is_none(&self) -> bool {
        *self == Self::Mib(0)
    }
}

/// A byte count in GiB with one decimal, as the app shows memory: `6.1`.
// reason: display-only; the imprecision is cosmetic
#[allow(clippy::cast_precision_loss)]
#[must_use]
pub fn gib(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / f64::from(1u32 << 30))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_amount_is_in_gib_to_a_tenth_and_in_mib_under_one() {
        const MIB: u64 = 1 << 20;
        for (bytes, shown) in [
            (6 * 1024 * MIB + 400 * MIB, Amount::Gib("6.4".into())),
            (103 * MIB, Amount::Gib("0.1".into())),
            (102 * MIB, Amount::Mib(100)),
            (52 * MIB, Amount::Mib(50)),
            (6 * MIB, Amount::Mib(10)),
            (4 * MIB, Amount::Mib(0)),
            (0, Amount::Mib(0)),
        ] {
            assert_eq!(Amount::of(bytes), shown, "{bytes}");
        }
        assert!(Amount::of(0).is_none());
        assert!(!Amount::of(6 * MIB).is_none());
    }

    /// Bytes an event lacks are unknown, and unknown bytes are left out.
    #[test]
    fn unknown_bytes_are_absent() {
        let json = serde_json::json!({
            "backends": [{"feature": "tts", "stage": 1, "source": "s", "model": "m", "ram_bytes": 7}]
        });
        let event: BackendMemoryEvent = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(event.backends[0].gpu_bytes, None);
        assert_eq!(event.backends[0].ram_bytes, Some(7));
        assert_eq!(serde_json::to_value(&event).unwrap(), json);
    }
}
