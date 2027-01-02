use std::path::Path;

use mandrake_common::FourCC;
use tracing::info;

use super::M3_MAX_VISITED;

pub(super) const PREFS_HEADER: usize = 0x40;
pub(super) const PREFS_GROUP_AT: usize = 0x24;
pub(super) const PREFS_DATA_OFFSET_AT: usize = 0x2c;
pub(super) const PREFS_DEFAULT_DIFFICULTY: i16 = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3Prefs {
    pub flags: u32,
    pub difficulty: i16,
    pub visited: Vec<FourCC>,
}

impl Default for M3Prefs {
    fn default() -> Self {
        Self {
            flags: 0,
            difficulty: PREFS_DEFAULT_DIFFICULTY,
            visited: Vec::new(),
        }
    }
}

impl M3Prefs {
    pub fn read(game_dir: &Path) -> Self {
        let path = game_dir.join("preferences").join("game");
        match mandrake_common::game_vfs().read_file(&path.to_string_lossy()) {
            Ok(data) => Self::from_file(&data),
            Err(e) => {
                info!(
                    "Myth III menus: no preferences ({}: {e}); using defaults",
                    path.display()
                );
                Self::default()
            }
        }
    }

    pub fn from_file(file: &[u8]) -> Self {
        if file.get(PREFS_GROUP_AT..PREFS_GROUP_AT + 8) != Some(b"prefgame".as_slice()) {
            return Self::default();
        }
        let data_offset = file
            .get(PREFS_DATA_OFFSET_AT..PREFS_DATA_OFFSET_AT + 4)
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map(|b| u32::from_be_bytes(b) as usize)
            .unwrap_or(PREFS_HEADER)
            .max(PREFS_HEADER);
        let Some(body) = file.get(data_offset..) else {
            return Self::default();
        };
        if body.len() < 8 {
            return Self::default();
        }
        let flags = u32::from_be_bytes([body[0], body[1], body[2], body[3]]);
        let raw_diff = i16::from_be_bytes([body[4], body[5]]);
        let difficulty = if (0..5).contains(&raw_diff) {
            raw_diff
        } else {
            PREFS_DEFAULT_DIFFICULTY
        };
        let count = (u16::from_be_bytes([body[6], body[7]]) as usize).min(M3_MAX_VISITED);
        let mut visited = Vec::with_capacity(count);
        for i in 0..count {
            let off = 8 + i * 4;
            let Some(bytes) = body.get(off..off + 4) else {
                break;
            };
            let id = FourCC([bytes[0], bytes[1], bytes[2], bytes[3]]);
            if bytes != [0; 4] && bytes != [0xff; 4] && !visited.contains(&id) {
                visited.push(id);
            }
        }
        Self {
            flags,
            difficulty,
            visited,
        }
    }

    pub fn visited(&self, level: FourCC) -> bool {
        self.visited.contains(&level)
    }
}
