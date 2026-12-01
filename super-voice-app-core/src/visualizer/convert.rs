// SPDX-License-Identifier: GPL-3.0-only
//! Conversions between counts and f32 that the drawing code shares.

// reason: counts and indices here are tiny (bands, bars, samples), so the
// conversions to and from f32 are exact
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
mod casts {
    pub fn usize_to_f32(n: usize) -> f32 {
        n as f32
    }

    pub fn f32_to_usize(n: f32) -> usize {
        n.max(0.0) as usize
    }
}
pub(crate) use casts::{f32_to_usize, usize_to_f32};
