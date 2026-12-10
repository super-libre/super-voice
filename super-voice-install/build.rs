// SPDX-License-Identifier: GPL-3.0-only
//! The installer's icon and version resource on Windows: see
//! `build-support/windows_resource.rs`.

include!("../build-support/windows_resource.rs");

fn main() {
    windows_resource("Super Voice installer", None);
}
