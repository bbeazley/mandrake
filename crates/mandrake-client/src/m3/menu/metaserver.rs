use mandrake_session::{
    MetaserverAction, MetaserverRequest, MetaserverSessionEvent, MetaserverSettings,
};

use super::{M3MenuStep, M3Menus};
use crate::metaserver::{
    MenuMetaserverRuntime, ShellMetaserverRequest, note_metaserver_action_for_cli_override,
    report_metaserver_score_once, resolve_metaserver_settings_for_disk_save,
    update_metaserver_user_id,
};

impl M3Menus {
    pub(crate) fn set_net_waker(&mut self, waker: Option<mandrake_net::transport::Waker>) {
        if let Some(waker) = waker {
            if !self.metaserver_waker_set {
                self.metaserver.set_waker(Some(waker.clone()));
                self.metaserver_waker_set = true;
            }
            self.net.set_waker(Some(waker));
        } else {
            self.metaserver.set_waker(None);
            self.metaserver_waker_set = false;
            self.net.set_waker(None);
        }
    }

    pub fn metaserver_is_active(&self) -> bool {
        self.metaserver.is_active()
    }

    pub fn active_metaserver_game_id(&self) -> u32 {
        self.active_metaserver_game_id
    }

    pub fn metaserver_user_id(&self) -> u32 {
        self.metaserver_user_id
    }

    pub fn metaserver_settings(&self) -> &MetaserverSettings {
        &self.metaserver_settings
    }

    pub fn disconnect_metaserver(&mut self) {
        self.active_metaserver_game_id = 0;
        self.metaserver_user_id = 0;
        self.score_reported_for_match = false;
        let _ = self.metaserver.send_request(MetaserverRequest::Disconnect);
    }

    pub fn metaserver_step(
        &mut self,
        mut game: Option<&mut crate::m3::net::M3NetWindow>,
    ) -> M3MenuStep {
        let mut combined = M3MenuStep::default();
        let incoming = self.metaserver.poll();
        for event in incoming {
            update_metaserver_user_id(&mut self.metaserver_user_id, &event);
            self.session.metaserver_event(event);
            combined.merge(self.pump_requests_with_game(game.as_deref_mut()));
        }
        let now_ms = self.now_ms();
        self.session
            .metaserver_action(MetaserverAction::Tick { now_ms });
        combined.merge(self.pump_requests_with_game(game));
        self.drain_metaserver_requests();
        combined
    }

    pub fn poll_metaserver_in_game(
        &mut self,
        game: Option<&mut crate::m3::net::M3NetWindow>,
    ) -> M3MenuStep {
        if !self.metaserver.is_active() && self.session.metaserver_screen().is_none() {
            return M3MenuStep::default();
        }
        self.metaserver_step(game)
    }

    pub fn drain_metaserver_requests(&mut self) {
        let Self {
            session,
            metaserver,
            active_metaserver_game_id,
            metaserver_user_id,
            score_reported_for_match,
            metaserver_settings,
            disk_metaserver_host_override,
            cli_metaserver_host,
            metaserver_settings_path,
            game_dir,
            dialogs,
            #[cfg(not(target_arch = "wasm32"))]
            net,
            ..
        } = self;
        let mut runtime = MenuMetaserverRuntime {
            conn: metaserver,
            active_game_id: active_metaserver_game_id,
            user_id: metaserver_user_id,
            score_reported_for_match,
            recording_stream: None,
            log_prefix: "Myth III metaserver",
        };
        runtime.drain_session_requests(session, |special| match special {
            ShellMetaserverRequest::SwitchPlugin(_) => {}
            ShellMetaserverRequest::SaveSettings(ms) => {
                *metaserver_settings = ms.clone();
                dialogs.set_metaserver_settings(Some(ms.clone()));
                let to_save = resolve_metaserver_settings_for_disk_save(
                    ms,
                    disk_metaserver_host_override,
                    cli_metaserver_host,
                );
                if let Some(path) = metaserver_settings_path.as_ref() {
                    let result = if crate::settings::user_net_profile_path().as_deref()
                        == Some(path.as_path())
                    {
                        crate::settings::save_user_m3_metaserver_settings(&to_save, Some(game_dir))
                    } else if crate::settings::is_net_profile_path(path) {
                        crate::settings::save_m3_metaserver_settings_to_profile(
                            path,
                            &to_save,
                            Some(game_dir),
                        )
                    } else {
                        crate::settings::save_m3_metaserver_settings(path, &to_save)
                    };
                    if let Err(err) = result {
                        tracing::warn!(
                            "settings: Myth III metaserver settings were not saved: {err}"
                        );
                    }
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            ShellMetaserverRequest::ProxyConnect {
                host,
                port,
                allow_private,
            } => {
                if !host.is_empty() && port != 0 {
                    net.start_proxy_peer(host, port, allow_private);
                }
            }
        });
    }

    pub fn report_metaserver_game_started(
        &mut self,
        sim: &mandrake_m3_sim::M3Sim,
        net: &crate::m3::net::M3NetWindow,
    ) {
        self.score_reported_for_match = false;
        if self.session.active_game_is_metaserver() && net.play.is_host() {
            let teams = crate::m3::metaserver::m3_game_player_teams_from_sim(
                self.active_metaserver_game_id,
                sim,
                &net.play.header,
                &net.play.lobby_players,
            );
            self.session
                .metaserver_event(MetaserverSessionEvent::GamePlayerTeamsReady(teams));
            self.drain_metaserver_requests();
        }
    }

    pub fn report_metaserver_game_score(
        &mut self,
        sim: &mandrake_m3_sim::M3Sim,
        net: &crate::m3::net::M3NetWindow,
    ) {
        let game_id = self.active_metaserver_game_id;
        let user_id = self.metaserver_user_id;
        if report_metaserver_score_once(
            &mut self.session,
            &mut self.score_reported_for_match,
            net.play.is_host(),
            || {
                let dropped = net.play.dropped_slots();
                crate::m3::metaserver::m3_game_score_from_sim(
                    game_id,
                    user_id,
                    sim,
                    &net.play.header,
                    &net.play.lobby_players,
                    &dropped,
                )
            },
        ) {
            self.drain_metaserver_requests();
        }
    }

    pub fn metaserver_action(&mut self, action: MetaserverAction) -> M3MenuStep {
        note_metaserver_action_for_cli_override(&action, &mut self.cli_metaserver_host);
        self.session.metaserver_action(action);
        let step = self.pump_requests();
        self.drain_metaserver_requests();
        step
    }
}
