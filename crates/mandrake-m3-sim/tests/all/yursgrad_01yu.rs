use std::collections::BTreeSet;

use mandrake_common::FourCC;
use mandrake_m3_sim::projectiles::{DEATH_NORMAL, kill_monster};
use mandrake_m3_sim::{M3GameOutcomeKind, M3PlayerCommand, M3Sim, m3_dir};
use mandrake_tag::m3::open_m3_tags;

fn open_01yu_solo(difficulty: u8, seed: u32) -> Option<M3Sim> {
    let dir = m3_dir();
    if !dir.join("tags/small.tag").is_file() {
        eprintln!(
            "Notice: Myth III data not found ({}), skipping",
            dir.display()
        );
        return None;
    }
    let archive = open_m3_tags(&dir).expect("open Myth III tag archives");
    let sim = M3Sim::new_solo(&archive, FourCC(*b"01yu"), difficulty, seed)
        .expect("initialize 01yu solo");
    Some(sim)
}

#[test]
fn yursgrad_01yu_every_map_action_tag_is_handled() {
    let Some(sim) = open_01yu_solo(2, 0x1234_5678) else {
        return;
    };
    let supported: BTreeSet<[u8; 4]> = [
        *b"acli",
        *b"atta",
        *b"ctrl",
        *b"endg",
        *b"fade",
        *b"gene",
        *b"mele",
        *b"move",
        *b"obmo",
        *b"plat",
        *b"plmo",
        *b"soun",
        *b"squa",
        *b"surr",
        *b"tuni",
        [0xff, 0xff, 0xff, 0xff],
    ]
    .into_iter()
    .collect();

    for act in &sim.data.map_actions.actions {
        let tag = act.tag.to_be_bytes();
        assert!(
            supported.contains(&tag),
            "unhandled map action tag {:?} (id={}) in 01yu",
            FourCC(tag),
            act.identifier
        );
    }
}

#[test]
fn yursgrad_01yu_solo_spawns_forces_emits_events_and_advances_waves() {
    let Some(mut sim) = open_01yu_solo(2, 0x2026_0101) else {
        return;
    };

    let snap0 = sim.snapshot();
    assert_eq!(snap0.tick, 0);
    assert!(snap0.game_over.is_none());
    assert!(!snap0.scenery.is_empty(), "expected scenery on 01yu");

    let team0_alive = snap0
        .monsters
        .iter()
        .filter(|m| m.team_index == 0 && m.alive)
        .count();
    let team1_alive = snap0
        .monsters
        .iter()
        .filter(|m| m.team_index == 1 && m.alive)
        .count();
    let controllable: Vec<i16> = snap0
        .monsters
        .iter()
        .filter(|m| m.controllable)
        .map(|m| m.monster_id)
        .collect();
    assert!(
        team0_alive >= 30,
        "expected defenders + villagers, got {team0_alive}"
    );
    assert!(team1_alive >= 40, "expected enemy waves, got {team1_alive}");
    assert!(
        !controllable.is_empty(),
        "expected controllable player units"
    );
    assert!(
        snap0.camera_hint.is_some(),
        "expected initial obmo camera hint at tick 0"
    );

    let first_ctrl = snap0
        .monsters
        .iter()
        .find(|m| m.controllable)
        .expect("controllable unit");
    let start_xy = (first_ctrl.x, first_ctrl.y);
    let enemy_positions_before: Vec<(usize, i32, i32)> = snap0
        .monsters
        .iter()
        .filter(|m| m.team_index == 1 && m.alive)
        .map(|m| (m.monster_index, m.x, m.y))
        .collect();

    sim.push_player_command(M3PlayerCommand::Move {
        unit_ids: vec![first_ctrl.monster_id],
        waypoints: vec![(start_xy.0 + 0x800, start_xy.1)],
        formation: 0,
        facing: None,
    });

    let mut total_sounds = Vec::new();
    let mut total_narrations = Vec::new();
    for _ in 0..400 {
        sim.step().expect("step solo 01yu");
        total_sounds.extend(sim.drain_sound_events());
        total_narrations.extend(sim.drain_narration_events());
    }

    assert!(
        total_sounds.len() >= 3,
        "expected at least 3 intro sound events by tick 400, got {}",
        total_sounds.len()
    );
    assert!(
        total_narrations.len() >= 3,
        "expected at least 3 narration events by tick 400, got {}",
        total_narrations.len()
    );

    let snap400 = sim.snapshot();
    assert!(snap400.subtitle.is_some(), "expected active subtitle");

    let enemies_moved = enemy_positions_before
        .iter()
        .filter(|&&(mi, bx, by)| {
            let m = &snap400.monsters[mi];
            m.x != bx || m.y != by
        })
        .count();
    assert!(
        enemies_moved >= 10,
        "expected enemy wave platoons to advance, only {enemies_moved} moved"
    );
}

#[test]
fn yursgrad_01yu_defeat_triggers_when_villagers_die() {
    let Some(mut sim) = open_01yu_solo(2, 0x2026_0202) else {
        return;
    };

    let villager_indices: Vec<usize> = sim
        .monsters
        .iter()
        .enumerate()
        .filter(|(_, m)| {
            m.team == 0 && (m.unit_tag == FourCC(*b"00pc") || m.unit_tag == FourCC(*b"01gq"))
        })
        .map(|(i, _)| i)
        .collect();
    assert!(
        villager_indices.len() >= 10,
        "expected villagers on 01yu, found {}",
        villager_indices.len()
    );

    for vi in villager_indices {
        kill_monster(
            &sim.data,
            &mut sim.rng,
            &mut sim.objects,
            &mut sim.monsters,
            &mut sim.projectiles,
            vi,
            DEATH_NORMAL,
        );
    }

    for _ in 0..32 {
        sim.step().expect("step after villager deaths");
        if sim.snapshot().game_over.is_some() {
            break;
        }
    }

    let outcome = sim
        .snapshot()
        .game_over
        .expect("defeat end_game should trigger when villagers die");
    assert_eq!(outcome.kind, M3GameOutcomeKind::Defeat);
    for _ in 0..200 {
        sim.step().expect("step defeat fade");
        if sim.snapshot().fade.is_some() {
            break;
        }
    }
    assert!(
        sim.snapshot().fade.is_some(),
        "expected fade action to activate after defeat delay"
    );

    let report = sim.carnage_report();
    assert_eq!(report.outcome, Some(outcome));
    let formatted = report.to_string();
    assert!(formatted.contains("DEFEAT"), "report:\n{formatted}");
}

#[test]
fn yursgrad_01yu_defeat_triggers_when_connacht_dies() {
    let Some(mut sim) = open_01yu_solo(2, 0x2026_0404) else {
        return;
    };

    let connacht = sim
        .monsters
        .iter()
        .position(|m| m.identifier == 10000)
        .expect("Connacht marker 10000 on 01yu");
    kill_monster(
        &sim.data,
        &mut sim.rng,
        &mut sim.objects,
        &mut sim.monsters,
        &mut sim.projectiles,
        connacht,
        DEATH_NORMAL,
    );

    for _ in 0..32 {
        sim.step().expect("step after Connacht dies");
        if sim.snapshot().game_over.is_some() {
            break;
        }
    }

    let outcome = sim
        .snapshot()
        .game_over
        .expect("defeat end_game should trigger when Connacht dies");
    assert_eq!(outcome.kind, M3GameOutcomeKind::Defeat);
}

#[test]
fn yursgrad_01yu_victory_triggers_when_enemy_waves_defeated() {
    let Some(mut sim) = open_01yu_solo(2, 0x2026_0303) else {
        return;
    };

    let enemy_indices: Vec<usize> = sim
        .monsters
        .iter()
        .enumerate()
        .filter(|(_, m)| m.team == 1 && m.alive)
        .map(|(i, _)| i)
        .collect();
    assert!(!enemy_indices.is_empty());

    for ei in enemy_indices {
        kill_monster(
            &sim.data,
            &mut sim.rng,
            &mut sim.objects,
            &mut sim.monsters,
            &mut sim.projectiles,
            ei,
            DEATH_NORMAL,
        );
    }

    for _ in 0..64 {
        sim.step().expect("step after clearing enemies");
        if sim.snapshot().game_over.is_some() {
            break;
        }
    }

    let outcome = sim
        .snapshot()
        .game_over
        .expect("victory end_game should trigger when enemy waves are defeated");
    assert_eq!(outcome.kind, M3GameOutcomeKind::Victory);
    for _ in 0..260 {
        sim.step().expect("step victory fade");
        if sim.snapshot().fade.is_some() {
            break;
        }
    }
    assert!(
        sim.snapshot().fade.is_some(),
        "expected fade action to activate after victory delay"
    );

    let report = sim.carnage_report();
    assert_eq!(report.outcome, Some(outcome));
    let formatted = report.to_string();
    assert!(formatted.contains("VICTORY"), "report:\n{formatted}");
}
