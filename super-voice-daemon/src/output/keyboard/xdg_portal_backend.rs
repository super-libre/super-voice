// SPDX-License-Identifier: GPL-3.0-only

use crate::portal::remote_desktop::{self, Session};
use crate::portal::{PORTAL_BUS, PORTAL_PATH};
use anyhow::Result;
use log::{debug, info};
use std::sync::Arc;

const REMOTE_DESKTOP_IFACE: &str = "org.freedesktop.portal.RemoteDesktop";

const XKB_KEY_BACKSPACE: i32 = 0xFF08;
const XKB_KEY_SPACE: i32 = 0x0020;

/// Types through the daemon's `RemoteDesktop` portal session
/// ([`remote_desktop`]), which it shares with whatever else the daemon does
/// on the desktop, so the user is asked once.
pub struct XdgPortalBackend {
    session: Arc<Session>,
}

impl XdgPortalBackend {
    /// Check whether the `RemoteDesktop` portal interface is available.
    pub async fn is_available() -> bool {
        let Ok(conn) = zbus::Connection::session().await else {
            debug!("XDG Portal check: no session bus");
            return false;
        };

        let Ok(proxy) =
            zbus::Proxy::new(&conn, PORTAL_BUS, PORTAL_PATH, REMOTE_DESKTOP_IFACE).await
        else {
            debug!("XDG Portal check: failed to create proxy");
            return false;
        };

        match proxy.get_property::<u32>("AvailableDeviceTypes").await {
            Ok(types) => {
                debug!("XDG Portal check: AvailableDeviceTypes = {types}");
                // bit 0 = keyboard
                types & 1 != 0
            }
            Err(e) => {
                debug!("XDG Portal check: AvailableDeviceTypes failed: {e}");
                false
            }
        }
    }

    /// Take the daemon's portal session, opening it when there is none yet,
    /// which asks the user (async: call from the daemon's async context).
    pub async fn new() -> Result<Self> {
        let session = remote_desktop::shared().session().await?;
        info!("XDG Desktop Portal write method ready");
        Ok(Self { session })
    }

    /// The session to type through. One the desktop has closed since (the
    /// user stopped it) is swapped for the daemon's current one, which asks
    /// again, rather than failing every recording until a restart.
    async fn session(&mut self) -> Result<Arc<Session>> {
        if self.session.is_closed() {
            self.session = remote_desktop::shared().session().await?;
        }
        Ok(Arc::clone(&self.session))
    }

    /// Type each character as its own keysym, with no modifier around it.
    ///
    /// The compositor chooses the key and the level. GNOME and KDE press Shift
    /// for a keysym on a shifted level, and COSMIC commits a printable keysym
    /// as text. Holding Shift ourselves does not work everywhere: COSMIC
    /// treats each keysym as a tap and releases it at once, so the Shift was
    /// gone before the letter arrived and every capital came out lowercase.
    ///
    /// Each press and release waits for the portal's answer, and a key is
    /// released even when typing fails: see [`crate::portal::keys`].
    pub async fn type_text(&mut self, text: &str) -> Result<()> {
        let session = self.session().await?;
        for ch in text.chars() {
            session.tap_keysym(char_to_keysym(ch)).await?;
        }
        Ok(())
    }

    /// Press the Space key once, as its own keysym, and release it even
    /// when the press fails: see [`crate::portal::keys`].
    pub async fn tap_space(&mut self) -> Result<()> {
        self.session().await?.tap_keysym(XKB_KEY_SPACE).await
    }

    pub async fn backspace_n(&mut self, n: usize) -> Result<()> {
        let session = self.session().await?;
        for _ in 0..n {
            session.tap_keysym(XKB_KEY_BACKSPACE).await?;
        }
        Ok(())
    }
}

/// The keysym that produces `ch`: `S` for `S` and `!` for `!`, never the
/// unshifted key under it. That also keeps a character correct on a layout
/// other than US, where it may sit on a different key or level.
fn char_to_keysym(ch: char) -> i32 {
    let cp = ch as u32;
    // cp ≤ 0x10_FFFF (Unicode max). For the direct-map range (≤ 0xFF) and
    // the high-keysym range (0x0100_0000 | cp ≤ 0x011F_FFFF) the result
    // fits in i32; TryFrom with saturating fallback preserves behavior for
    // any realistic Unicode code point.
    match cp {
        0x20..=0x7E | 0xA0..=0xFF => i32::try_from(cp).unwrap_or(i32::MAX),
        0x0A => 0xFF0D,
        0x09 => 0xFF09,
        _ => i32::try_from(0x0100_0000_u32 | cp).unwrap_or(i32::MAX),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A shifted character is sent as itself. Sent as Shift plus the key
    /// under it, COSMIC typed `super stt` for `Super STT` and `1` for `!`.
    #[test]
    fn a_character_is_sent_as_its_own_keysym() {
        let cases = [
            ('a', 0x61),
            ('S', 0x53),
            ('!', 0x21),
            ('"', 0x22),
            ('~', 0x7E),
            ('é', 0xE9),
            ('€', 0x0100_20AC),
            ('\n', 0xFF0D),
            ('\t', 0xFF09),
        ];
        for (ch, keysym) in cases {
            assert_eq!(char_to_keysym(ch), keysym, "{ch:?}");
        }
    }
}
