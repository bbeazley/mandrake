use std::path::PathBuf;

use mandrake_m3_sim::{M3PlayerCommand, M3Sim};
use mandrake_rec::command::{CommandPacket, CommandPayload, CommandType, TickCommands, Waypoint};
use mandrake_rec::m3::{M3PlayerInfo, M3Recording, M3RecordingHeader, M3Thumbnail};
use tracing::{info, warn};

pub(super) struct M3LiveRecorder {
    pub(super) header: M3RecordingHeader,
    pub(super) tick_commands: Vec<TickCommands>,
    pub(super) last_checkpoint_tick: u32,
    pub(super) last_recording_dir: Option<PathBuf>,
    pub(super) pending_write: Option<std::thread::JoinHandle<()>>,
}

impl Drop for M3LiveRecorder {
    fn drop(&mut self) {
        self.join_pending_write();
    }
}

impl M3LiveRecorder {
    pub(super) fn default_solo_players() -> Vec<M3PlayerInfo> {
        vec![
            M3PlayerInfo {
                slot: 0,
                team: 0,
                field_02: 0,
                flags: 0,
                captain: -1,
                net_id: 0,
                name: "Light".to_owned(),
                team_name: String::new(),
                primary_color: [0xffff, 0xffff, 0xffff],
                secondary_color: [0xffff, 0xffff, 0xffff],
            },
            M3PlayerInfo {
                slot: 1,
                team: 1,
                field_02: 1,
                flags: 0,
                captain: -1,
                net_id: 0,
                name: "Dark".to_owned(),
                team_name: String::new(),
                primary_color: [0x4000, 0x4000, 0x4000],
                secondary_color: [0x4000, 0x4000, 0x4000],
            },
            M3PlayerInfo {
                slot: 2,
                team: 2,
                field_02: 1,
                flags: 0,
                captain: -1,
                net_id: 0,
                name: "Neutral".to_owned(),
                team_name: String::new(),
                primary_color: [0x4000, 0x0000, 0x0000],
                secondary_color: [0x4000, 0x0000, 0x0000],
            },
        ]
    }

    pub(super) fn new_solo(sim: &M3Sim, last_recording_dir: Option<PathBuf>) -> Option<Self> {
        let mesh_id = sim.data.film.header.mesh_tag_id;
        if mesh_id == mandrake_session::m3::M3_TRAINING_LEVEL {
            return None;
        }
        let header = M3RecordingHeader {
            name: "Last Recording".to_owned(),
            tag_type: M3RecordingHeader::TAG_TYPE,
            tag_id: mesh_id,
            version: 3,
            sub_version: 0,
            commands_offset: M3RecordingHeader::FIXED_HEADER_SIZE as u32,
            end_tick: 0,
            mode: 2,
            game_type: 13,
            game_options_flags: sim.data.film.header.game_options_flags,
            time_limit: 0,
            mesh_tag_id: mesh_id,
            difficulty: sim.difficulty,
            max_players: 16,
            team_size: -1,
            initial_seed: sim.data.film.header.initial_seed,
            planning_time: 0,
            local_player: 0,
            timestamp: crate::m3_menu::current_m3_timestamp(),
            active_plugins: sim.data.film.header.active_plugins.clone(),
            players: Self::default_solo_players(),
            thumbnail: None,
            monster_initializers: sim.data.film.header.monster_initializers.clone(),
        };
        Some(Self {
            header,
            tick_commands: Vec::new(),
            last_checkpoint_tick: 0,
            last_recording_dir,
            pending_write: None,
        })
    }

    pub(super) fn from_restored(sim: &M3Sim, last_recording_dir: Option<PathBuf>) -> Option<Self> {
        let mesh_id = sim.data.film.header.mesh_tag_id;
        if mesh_id == mandrake_session::m3::M3_TRAINING_LEVEL {
            return None;
        }
        let mut header = sim.data.film.header.clone();
        header.name = "Last Recording".to_owned();
        header.tag_type = M3RecordingHeader::TAG_TYPE;
        header.sub_version = 0;
        header.thumbnail = None;
        if header.players.is_empty() {
            header.players = Self::default_solo_players();
        }
        Some(Self {
            header,
            tick_commands: sim.data.film.tick_commands.clone(),
            last_checkpoint_tick: sim.tick,
            last_recording_dir,
            pending_write: None,
        })
    }

    pub(super) fn push_packet(&mut self, packet: CommandPacket) {
        if let Some(last) = self.tick_commands.last_mut()
            && last.tick == packet.tick
        {
            last.commands.push(packet);
            return;
        }
        let tick = packet.tick;
        self.tick_commands.push(TickCommands {
            tick,
            commands: vec![packet],
        });
    }

    pub(super) fn record_player_command(&mut self, tick: u32, cmd: &M3PlayerCommand, sim: &M3Sim) {
        let (wire, raw) = super::net::encode_player_command(cmd, sim);
        let mut packet = CommandPacket::parse(tick, 0, wire, &raw);
        // CommandPacket::parse caps MovementCommand.waypoints at MAX_WAYPOINTS (4),
        // while keeping the full wire bytes in raw_payload. Preserve all waypoints
        // in the parsed payload too so in-memory consumers see the full path.
        if let (M3PlayerCommand::Move { waypoints, .. }, CommandPayload::Movement(movement)) =
            (cmd, &mut packet.payload)
            && waypoints.len() > movement.waypoints.len()
        {
            movement.waypoints = waypoints
                .iter()
                .map(|&(x, y)| Waypoint {
                    x,
                    y,
                    facing_x: 0,
                    facing_y: 0,
                })
                .collect();
        }
        self.push_packet(packet);
    }

    pub(super) fn record_sync(&mut self, tick: u32, rng_state: u32) {
        self.push_packet(CommandPacket {
            tick,
            player_index: 0,
            command_type: CommandType::Sync,
            payload: mandrake_rec::writer::sync_command(rng_state, tick),
            raw_payload: Vec::new(),
        });
    }

    pub(super) fn snapshot_recording(
        &self,
        end_tick: u32,
        thumbnail: Option<M3Thumbnail>,
    ) -> M3Recording {
        let mut header = self.header.clone();
        header.end_tick = end_tick;
        header.timestamp = crate::m3_menu::current_m3_timestamp();
        header.thumbnail = thumbnail.or_else(|| Some(M3Thumbnail::black()));
        M3Recording {
            header,
            tick_commands: self.tick_commands.clone(),
        }
    }

    pub(super) fn join_pending_write(&mut self) {
        if let Some(handle) = self.pending_write.take() {
            let _ = handle.join();
        }
    }

    pub(super) fn write_last_recording(
        &mut self,
        end_tick: u32,
        thumbnail: Option<M3Thumbnail>,
    ) -> Option<PathBuf> {
        self.join_pending_write();
        let dir = self.last_recording_dir.as_deref()?;
        let rec = self.snapshot_recording(end_tick, thumbnail);
        match crate::m3_menu::write_m3_last_recording(dir, &rec) {
            Ok(path) => {
                self.last_checkpoint_tick = end_tick;
                info!(
                    "Myth III recording: wrote {} at tick {end_tick}",
                    path.display()
                );
                Some(path)
            }
            Err(e) => {
                warn!("Myth III recording: failed to write Last Recording: {e}");
                None
            }
        }
    }

    pub(super) fn write_last_recording_async(
        &mut self,
        end_tick: u32,
        thumbnail: Option<M3Thumbnail>,
    ) {
        let Some(dir) = self.last_recording_dir.clone() else {
            return;
        };
        if let Some(handle) = self.pending_write.as_ref() {
            if !handle.is_finished() {
                return;
            }
            self.join_pending_write();
        }
        let rec = self.snapshot_recording(end_tick, thumbnail);
        self.last_checkpoint_tick = end_tick;
        match std::thread::Builder::new()
            .name("m3-rec-writer".to_owned())
            .spawn(
                move || match crate::m3_menu::write_m3_last_recording(&dir, &rec) {
                    Ok(path) => {
                        info!(
                            "Myth III recording: wrote {} at tick {end_tick}",
                            path.display()
                        );
                    }
                    Err(e) => {
                        warn!("Myth III recording: failed to write Last Recording: {e}");
                    }
                },
            ) {
            Ok(handle) => {
                self.pending_write = Some(handle);
            }
            Err(e) => {
                warn!("Myth III recording: failed to spawn writer thread: {e}");
            }
        }
    }

    pub(super) fn maybe_checkpoint(&mut self, tick: u32) {
        if self.last_recording_dir.is_some()
            && tick
                >= self
                    .last_checkpoint_tick
                    .saturating_add(crate::app::recording::CHECKPOINT_TICKS)
        {
            self.write_last_recording_async(tick, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandrake_common::FourCC;
    use mandrake_m3_sim::commands::{
        GENERAL_ACTION_GUARD, GENERAL_ACTION_RETREAT, GENERAL_ACTION_SCATTER,
        GENERAL_ACTION_SPECIAL, GENERAL_ACTION_STOP, GENERAL_ACTION_TAUNT,
    };
    use mandrake_rec::m3::{M3Command, decode_m3_command};
    use mandrake_tag::TagArchive;
    use mandrake_tag::m3::M3MeshTag;
    use mandrake_tag::tfl::GorTagHeader;

    fn synthetic_m3_sim() -> M3Sim {
        let mesh_id = FourCC(*b"01yu");
        let cell_bytes = 1024 * 32;
        let mut raw = vec![0u8; M3MeshTag::HEADER_SIZE + cell_bytes];
        raw[0x08..0x0a].copy_from_slice(&1u16.to_be_bytes());
        raw[0x0a..0x0c].copy_from_slice(&1u16.to_be_bytes());
        raw[0x18..0x1c].copy_from_slice(&(M3MeshTag::HEADER_SIZE as u32).to_be_bytes());
        raw[0x1c..0x20].copy_from_slice(&(cell_bytes as u32).to_be_bytes());
        let tag_header = GorTagHeader {
            name: "test".to_owned(),
            name_bytes: [0u8; 32],
            group: FourCC(*b"mesh"),
            id: mesh_id,
            reserved: 0,
            version: 1,
            unknown_2c: 0,
            flags: 0,
            offset: 0,
            size: raw.len() as u32,
            user_data: 0,
        };
        let archive = TagArchive::from_tfl_tags("test", vec![(tag_header, raw)]);
        M3Sim::new_solo_with_veterans(&archive, mesh_id, 2, 1, &[]).expect("synthetic M3 sim")
    }

    fn record_one(sim: &M3Sim, tick: u32, cmd: &M3PlayerCommand) -> CommandPacket {
        let mut rec = M3LiveRecorder::new_solo(sim, None).expect("solo recorder");
        rec.record_player_command(tick, cmd, sim);
        assert_eq!(rec.tick_commands.len(), 1);
        assert_eq!(rec.tick_commands[0].commands.len(), 1);
        let pkt = rec.tick_commands[0].commands[0].clone();
        let (wire, raw) = super::super::net::encode_player_command(cmd, sim);
        assert_eq!(pkt.command_type.to_u8(), wire);
        assert_eq!(pkt.raw_payload, raw);
        pkt
    }

    #[test]
    fn record_player_command_round_trips_all_variants() {
        let sim = synthetic_m3_sim();

        let pkt = record_one(
            &sim,
            10,
            &M3PlayerCommand::Move {
                unit_ids: vec![1, 2],
                waypoints: vec![(100, 200), (300, 400)],
                formation: 3,
                facing: Some(128),
            },
        );
        match decode_m3_command(&pkt) {
            Some(M3Command::Movement(m)) => {
                assert_eq!(m.flags, 0x18);
                assert_eq!(m.formation, 3);
                assert_eq!(m.facing, 128);
                assert_eq!(m.unit_ids, vec![1, 2]);
                assert_eq!(
                    m.waypoints.iter().map(|w| (w.x, w.y)).collect::<Vec<_>>(),
                    vec![(100, 200), (300, 400)]
                );
            }
            other => panic!("expected Movement, got {other:?}"),
        }

        let pkt = record_one(
            &sim,
            11,
            &M3PlayerCommand::Move {
                unit_ids: vec![5],
                waypoints: vec![(10, 20)],
                formation: 1,
                facing: None,
            },
        );
        match decode_m3_command(&pkt) {
            Some(M3Command::Movement(m)) => {
                assert_eq!(m.flags, 0x08);
                assert_eq!(m.facing, 0);
            }
            other => panic!("expected Movement, got {other:?}"),
        }

        let pkt = record_one(
            &sim,
            12,
            &M3PlayerCommand::Formation {
                unit_ids: vec![7, 8],
                formation: 4,
            },
        );
        match decode_m3_command(&pkt) {
            Some(M3Command::Movement(m)) => {
                assert_eq!(m.flags, 0x58);
                assert_eq!(m.formation, 4);
                assert_eq!(m.facing, 0);
                assert_eq!(m.unit_ids, vec![7, 8]);
                assert!(m.waypoints.is_empty());
            }
            other => panic!("expected Movement (Formation), got {other:?}"),
        }

        let pkt = record_one(
            &sim,
            13,
            &M3PlayerCommand::Attack {
                unit_ids: vec![1, 2],
                target_ids: vec![9, 10],
            },
        );
        match decode_m3_command(&pkt) {
            Some(M3Command::Target(t)) => {
                assert_eq!(t.flags, 0);
                assert_eq!(t.unit_ids, vec![1, 2]);
                assert_eq!(t.target_ids, vec![9, 10]);
            }
            other => panic!("expected Target, got {other:?}"),
        }

        for special in [false, true] {
            let pkt = record_one(
                &sim,
                14,
                &M3PlayerCommand::AttackLocation {
                    unit_ids: vec![3],
                    target: [1000, 2000, 300],
                    special,
                },
            );
            match decode_m3_command(&pkt) {
                Some(M3Command::AttackLocation(a)) => {
                    assert_eq!(a.flags, u16::from(special));
                    assert_eq!([a.target_x, a.target_y, a.target_z], [1000, 2000, 300]);
                    assert_eq!(a.unit_ids, vec![3]);
                }
                other => panic!("expected AttackLocation, got {other:?}"),
            }
        }

        let general_cases = [
            (
                M3PlayerCommand::Stop { unit_ids: vec![1] },
                GENERAL_ACTION_STOP,
            ),
            (
                M3PlayerCommand::Scatter { unit_ids: vec![2] },
                GENERAL_ACTION_SCATTER,
            ),
            (
                M3PlayerCommand::Guard { unit_ids: vec![3] },
                GENERAL_ACTION_GUARD,
            ),
            (
                M3PlayerCommand::Retreat { unit_ids: vec![4] },
                GENERAL_ACTION_RETREAT,
            ),
            (
                M3PlayerCommand::Taunt { unit_ids: vec![5] },
                GENERAL_ACTION_TAUNT,
            ),
            (
                M3PlayerCommand::Special {
                    unit_ids: vec![6],
                    target_id: None,
                    target_pos: None,
                },
                GENERAL_ACTION_SPECIAL,
            ),
        ];
        for (idx, (cmd, expected_action)) in general_cases.into_iter().enumerate() {
            let pkt = record_one(&sim, 20 + idx as u32, &cmd);
            match decode_m3_command(&pkt) {
                Some(M3Command::General(g)) => {
                    assert_eq!(g.action, expected_action);
                    assert_eq!(g.unit_ids, vec![(idx + 1) as u16]);
                }
                other => panic!("expected General({expected_action}), got {other:?}"),
            }
        }

        let pkt = record_one(
            &sim,
            30,
            &M3PlayerCommand::Special {
                unit_ids: vec![11],
                target_id: Some(22),
                target_pos: None,
            },
        );
        match decode_m3_command(&pkt) {
            Some(M3Command::Target(t)) => {
                assert_eq!(t.flags, 2);
                assert_eq!(t.unit_ids, vec![11]);
                assert_eq!(t.target_ids, vec![22]);
            }
            other => panic!("expected Special Target, got {other:?}"),
        }

        let pkt = record_one(
            &sim,
            31,
            &M3PlayerCommand::Special {
                unit_ids: vec![12],
                target_id: None,
                target_pos: Some([10, 20, 30]),
            },
        );
        match decode_m3_command(&pkt) {
            Some(M3Command::AttackLocation(a)) => {
                assert_eq!(a.flags, 1);
                assert_eq!([a.target_x, a.target_y, a.target_z], [10, 20, 30]);
                assert_eq!(a.unit_ids, vec![12]);
            }
            other => panic!("expected Special AttackLocation, got {other:?}"),
        }

        let pkt = record_one(
            &sim,
            32,
            &M3PlayerCommand::PickUp {
                unit_ids: vec![13],
                object_index: 4,
                object_identifier: 99,
            },
        );
        match decode_m3_command(&pkt) {
            Some(M3Command::PickUp(p)) => {
                assert_eq!(p.flags, 0);
                assert_eq!(p.object_index, 4);
                assert_eq!(p.object_identifier, 99);
                assert_eq!(p.unit_ids, vec![13]);
            }
            other => panic!("expected PickUp, got {other:?}"),
        }

        for activate in [false, true] {
            let pkt = record_one(
                &sim,
                33,
                &M3PlayerCommand::ObjectActivation {
                    unit_ids: vec![14, 15],
                    object_index: 7,
                    object_identifier: 101,
                    activate,
                },
            );
            match decode_m3_command(&pkt) {
                Some(M3Command::ObjectActivation(o)) => {
                    assert_eq!(o.flags, u16::from(activate));
                    assert_eq!(o.object_index, 7);
                    assert_eq!(o.object_identifier, 101);
                    assert_eq!(o.unit_ids, vec![14, 15]);
                }
                other => panic!("expected ObjectActivation, got {other:?}"),
            }
        }

        let pkt = record_one(
            &sim,
            34,
            &M3PlayerCommand::Rotate {
                unit_ids: vec![16, 17],
                delta_angle: -64,
                pivot: (5120, 10240),
                flags: 0x0002,
            },
        );
        match decode_m3_command(&pkt) {
            Some(M3Command::Rotation(r)) => {
                assert_eq!(r.flags, 0x0002);
                assert_eq!(r.delta_angle, -64);
                assert_eq!((r.pivot_x, r.pivot_y), (5120, 10240));
                assert_eq!(r.unit_ids, vec![16, 17]);
            }
            other => panic!("expected Rotation, got {other:?}"),
        }
    }

    #[test]
    fn multi_waypoint_move_preserves_all_waypoints_in_memory_and_on_disk() {
        let sim = synthetic_m3_sim();
        let waypoints = vec![
            (100, 1000),
            (200, 2000),
            (300, 3000),
            (400, 4000),
            (500, 5000),
            (600, 6000),
        ];
        let cmd = M3PlayerCommand::Move {
            unit_ids: vec![1, 2, 3],
            waypoints: waypoints.clone(),
            formation: 2,
            facing: Some(256),
        };
        let mut rec = M3LiveRecorder::new_solo(&sim, None).expect("solo recorder");
        rec.record_player_command(42, &cmd, &sim);

        let pkt = &rec.tick_commands[0].commands[0];
        let (_, expected_raw) = super::super::net::encode_player_command(&cmd, &sim);
        assert_eq!(pkt.raw_payload, expected_raw);

        match decode_m3_command(pkt) {
            Some(M3Command::Movement(m)) => {
                let got: Vec<(i32, i32)> = m.waypoints.iter().map(|w| (w.x, w.y)).collect();
                assert_eq!(got, waypoints);
            }
            other => panic!("expected Movement, got {other:?}"),
        }

        let film_bytes = rec
            .snapshot_recording(43, None)
            .to_bytes()
            .expect("encode film");
        let parsed = M3Recording::from_bytes(&film_bytes).expect("parse film");
        assert_eq!(parsed.tick_commands.len(), 1);
        assert_eq!(parsed.tick_commands[0].commands.len(), 1);
        assert_eq!(
            parsed.tick_commands[0].commands[0].raw_payload,
            expected_raw
        );
    }
}
