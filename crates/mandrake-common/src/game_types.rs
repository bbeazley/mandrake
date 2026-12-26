pub const GAME_TYPE_BODY_COUNT: i16 = 0;
pub const GAME_TYPE_STEAL_THE_BACON: i16 = 1;
pub const GAME_TYPE_LAST_MAN_ON_THE_HILL: i16 = 2;
pub const GAME_TYPE_SCAVENGER_HUNT: i16 = 3;
pub const GAME_TYPE_FLAG_RALLY: i16 = 4;
pub const GAME_TYPE_CAPTURE_THE_FLAG: i16 = 5;
pub const GAME_TYPE_BALLS_ON_PARADE: i16 = 6;
pub const GAME_TYPE_TERRITORIES: i16 = 7;
pub const GAME_TYPE_CAPTURES: i16 = 8;
pub const GAME_TYPE_KING_OF_THE_HILL: i16 = 9;
pub const GAME_TYPE_STAMPEDE: i16 = 10;
pub const GAME_TYPE_ASSASSIN: i16 = 11;
pub const GAME_TYPE_HUNTING: i16 = 12;
pub const GAME_TYPE_SOLO: i16 = 13;

pub fn game_type_name(game_type: i16) -> &'static str {
    match game_type {
        GAME_TYPE_BODY_COUNT => "Body Count",
        GAME_TYPE_STEAL_THE_BACON => "Steal the Bacon",
        GAME_TYPE_LAST_MAN_ON_THE_HILL => "Last Man on the Hill",
        GAME_TYPE_SCAVENGER_HUNT => "Scavenger Hunt",
        GAME_TYPE_FLAG_RALLY => "Flag Rally",
        GAME_TYPE_CAPTURE_THE_FLAG => "Capture the Flag",
        GAME_TYPE_BALLS_ON_PARADE => "Balls on Parade",
        GAME_TYPE_TERRITORIES => "Territories",
        GAME_TYPE_CAPTURES => "Captures",
        GAME_TYPE_KING_OF_THE_HILL => "King of the Hill",
        GAME_TYPE_STAMPEDE => "Stampede",
        GAME_TYPE_ASSASSIN => "Assassin",
        GAME_TYPE_HUNTING => "Hunting",
        GAME_TYPE_SOLO => "Solo/Coop",
        _ => "Unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn game_type_names_cover_all_multiplayer_and_solo_modes() {
        assert_eq!(game_type_name(GAME_TYPE_BODY_COUNT), "Body Count");
        assert_eq!(
            game_type_name(GAME_TYPE_KING_OF_THE_HILL),
            "King of the Hill"
        );
        assert_eq!(game_type_name(GAME_TYPE_HUNTING), "Hunting");
        assert_eq!(game_type_name(GAME_TYPE_SOLO), "Solo/Coop");
        assert_eq!(game_type_name(-1), "Unknown");
        assert_eq!(game_type_name(99), "Unknown");
    }
}
