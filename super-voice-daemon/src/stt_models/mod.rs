// SPDX-License-Identifier: GPL-3.0-only
//! STT model orchestration.
//!
//! The daemon no longer compiles model inference in-tree; every model is
//! served by an out-of-tree backend discovered on disk (see [`backends`]).
//! [`transcribe`] defines the common trait the hosts present; [`wasm`] and
//! [`subprocess`] are the two backend transports. [`download`] provisions a
//! backend's model files before it is spawned.
//!
//! The previous in-tree Whisper/Voxtral/online implementations now live in
//! their own standalone backend repositories.
pub mod backends;
pub mod dispatch;
pub mod download;
pub mod model_definition;
pub use model_definition::ModelDefinition;
pub mod subprocess;
// `SubprocessBackend::realtime_session` is the caller still to come.
#[cfg_attr(not(test), expect(dead_code))]
pub(crate) mod subprocess_realtime;
pub mod transcribe;
pub mod v1;
pub mod wasm;
