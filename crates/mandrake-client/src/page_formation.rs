//! A formation definition the web page hands the game (a player's own, fetched from their site),
//! used in place of the local folder's and the add-ons' when the formation choice is `auto`.
//! The definition is the player's to choose: each player's is sent to the others when a game
//! starts (Myth's sync formation command), so it holds in network games too.

use std::sync::Mutex;

static PAGE_FORMATION: Mutex<Option<mandrake_sim::formations::FormationDefinition>> =
    Mutex::new(None);

/// Sets the definition from a `form` tag's data (40 bytes), or a whole loose tag file as Myth's
/// local/formations folder holds one. Anything else clears it; returns whether it took.
pub fn set_formation(bytes: &[u8]) -> bool {
    let def = mandrake_sim::formations::FormationDefinition::from_tag(tag_data(bytes));
    if let Ok(mut f) = PAGE_FORMATION.lock() {
        *f = def;
    }
    def.is_some()
}

pub(crate) fn formation() -> Option<mandrake_sim::formations::FormationDefinition> {
    PAGE_FORMATION.lock().ok().and_then(|f| *f)
}

/// A loose tag file is a 64-byte header (its group and id, `form` `info`, at 36) and the data.
fn tag_data(bytes: &[u8]) -> &[u8] {
    const HEADER: usize = 64;
    if bytes.len() >= HEADER + 40 && &bytes[36..44] == b"forminfo" {
        &bytes[HEADER..]
    } else {
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_the_data_or_a_loose_tag() {
        let data: Vec<u8> = (0..40).collect();
        let mut file = vec![0u8; 64];
        file[36..44].copy_from_slice(b"forminfo");
        file.extend_from_slice(&data);
        assert_eq!(tag_data(&file), &data[..]);
        assert_eq!(tag_data(&data), &data[..]);
        assert!(set_formation(&file));
        assert_eq!(formation().unwrap().fields[0], 1);
        assert!(!set_formation(&[1, 2, 3]));
        assert!(formation().is_none());
    }
}
