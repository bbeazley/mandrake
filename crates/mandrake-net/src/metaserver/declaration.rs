//! A Mandrake client's declaration of itself to the metaserver.
//!
//! The game version and build a client reports say which game and which rules it plays (Mandrake reports
//! the original game's), so a metaserver can't tell programs apart by them. Mandrake declares itself in the
//! player data it sends at room login, in bytes the original game leaves zero (`unused_1a`):
//!
//! | Offset | Size | |
//! |---|---|---|
//! | 0x1a | 4 | `mdrk` |
//! | 0x1e | 1 | layout version, 1 |
//! | 0x1f | 1 | kind: 0 player, 1 host (a server, or a client hosting unattended), 2 bot |
//! | 0x20 | 2 | features, big-endian: [`FEATURE_ROOM_MOVE`] |
//! | 0x22 | 1 | Mandrake version: major |
//! | 0x23 | 1 | minor |
//! | 0x24 | 2 | patch, big-endian |
//!
//! A metaserver that doesn't know the declaration ignores those bytes, as the original game's clients do.
//! bagrada's room server reads it: bots are kept out of its tournament room, and a client that takes
//! [`super::wire::kind::ROOM_MOVE`] is moved by it before the room restarts.

/// The client takes the metaserver's room move packet and switches rooms by itself.
pub const FEATURE_ROOM_MOVE: u16 = 1 << 0;

const OFFSET: usize = 0x1a;
const MARK: &[u8; 4] = b"mdrk";
const LAYOUT: u8 = 1;
const LEN: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientKind {
    Player = 0,
    /// Hosts games unattended: a dedicated server, or a client set to host on its own.
    Host = 1,
    /// Plays by itself.
    Bot = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientDeclaration {
    pub kind: ClientKind,
    pub features: u16,
    pub version: (u8, u8, u16),
}

impl ClientDeclaration {
    /// A declaration carrying this build's Mandrake version.
    pub fn new(kind: ClientKind, features: u16) -> Self {
        Self {
            kind,
            features,
            version: this_version(),
        }
    }

    pub fn takes_room_move(&self) -> bool {
        self.features & FEATURE_ROOM_MOVE != 0
    }

    /// Writes the declaration into raw player data (`MetaserverPlayerData::to_bytes`), which is long enough
    /// for it whenever it holds the fixed part; shorter data is left alone.
    pub fn stamp(&self, player_data: &mut [u8]) {
        let Some(b) = player_data.get_mut(OFFSET..OFFSET + LEN) else {
            return;
        };
        b[0..4].copy_from_slice(MARK);
        b[4] = LAYOUT;
        b[5] = self.kind as u8;
        b[6..8].copy_from_slice(&self.features.to_be_bytes());
        b[8] = self.version.0;
        b[9] = self.version.1;
        b[10..12].copy_from_slice(&self.version.2.to_be_bytes());
    }

    /// Reads a declaration from raw player data, if it has one.
    pub fn read(player_data: &[u8]) -> Option<Self> {
        let b = player_data.get(OFFSET..OFFSET + LEN)?;
        if &b[0..4] != MARK || b[4] != LAYOUT {
            return None;
        }
        let kind = match b[5] {
            1 => ClientKind::Host,
            2 => ClientKind::Bot,
            _ => ClientKind::Player,
        };
        Some(Self {
            kind,
            features: u16::from_be_bytes([b[6], b[7]]),
            version: (b[8], b[9], u16::from_be_bytes([b[10], b[11]])),
        })
    }
}

fn this_version() -> (u8, u8, u16) {
    let mut parts = env!("CARGO_PKG_VERSION")
        .split(['.', '-', '+'])
        .map(|p| p.parse::<u32>().unwrap_or(0));
    let mut next = || parts.next().unwrap_or(0);
    let (major, minor, patch) = (next(), next(), next());
    (
        major.min(255) as u8,
        minor.min(255) as u8,
        patch.min(65535) as u16,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metaserver::wire::MetaserverPlayerData;

    #[test]
    fn stamps_into_the_original_games_unused_bytes_and_reads_back() {
        let mut raw = MetaserverPlayerData::default().to_bytes();
        let decl = ClientDeclaration {
            kind: ClientKind::Host,
            features: FEATURE_ROOM_MOVE,
            version: (0, 9, 2),
        };
        decl.stamp(&mut raw);
        assert_eq!(
            &raw[0x1a..0x26],
            &[b'm', b'd', b'r', b'k', 1, 1, 0, 1, 0, 9, 0, 2]
        );
        assert_eq!(ClientDeclaration::read(&raw), Some(decl));
        // The rest of the player data still reads as before.
        let parsed = MetaserverPlayerData::read(&raw).unwrap();
        assert_eq!(parsed.name, MetaserverPlayerData::default().name);
        assert_eq!(
            ClientDeclaration::read(&MetaserverPlayerData::default().to_bytes()),
            None
        );
    }

    #[test]
    fn carries_this_builds_version() {
        let (major, minor, patch) = this_version();
        assert_eq!(
            format!("{major}.{minor}.{patch}"),
            env!("CARGO_PKG_VERSION").split(['-', '+']).next().unwrap()
        );
    }
}
