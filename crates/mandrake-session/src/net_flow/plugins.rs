use mandrake_net::lobby::InvalidGame;

use super::{LobbyView, NetGame, NetState};
use crate::net::{
    GameKind, JoinFailed, JoinFailure, Lobby, NetRequest, Plugin, PluginDownload,
    description_valid, invalid_game_text, m3_data_text, missing_plugins, other_game_text,
    tfl_data_text,
};
use crate::session::{Session, State};
use crate::text::Text;

impl Session {
    pub(in crate::session) fn installed_plugins(&self) -> &[Plugin] {
        self.networking
            .as_ref()
            .map_or(&self.refreshed_installed_plugins, |n| n.plugins.as_slice())
    }

    pub(in crate::session) fn net_plugins_refreshed(&mut self, plugins: Vec<Plugin>) {
        self.plugin_fetch_state.checked_missing_plugins.clear();
        if let Some(networking) = &mut self.networking {
            networking.plugins = plugins;
        }
        let installed = self.effective_installed_plugins();
        match &mut self.state {
            State::Net(NetState::Active(net, LobbyView::MissingPlugins(missing))) => {
                *missing = missing_plugins(&net.lobby.description, &installed);
            }
            State::Net(NetState::Active(_, LobbyView::GameOptions(_))) => {
                self.refresh_open_game_options_mapsets();
            }
            _ => {}
        }
        self.recompute_metaserver_compatibility();
    }

    pub(in crate::session) fn refresh_open_game_options_mapsets(&mut self) {
        if matches!(
            self.state,
            State::Net(NetState::Active(_, LobbyView::GameOptions(_)))
        ) {
            let (mapsets, cooperative_mapsets, cooperative_all_mapsets) =
                self.build_options_mapsets();
            if let State::Net(NetState::Active(_, LobbyView::GameOptions(o))) = &mut self.state {
                o.mapsets = mapsets;
                o.cooperative_mapsets = cooperative_mapsets;
                o.cooperative_all_mapsets = cooperative_all_mapsets;
            }
        }
    }

    pub(in crate::session) fn finish_net_lobby_fetch(&mut self) {
        let installed = self.effective_installed_plugins();
        let missing = self
            .net_game()
            .map(|n| missing_plugins(&n.lobby.description, &installed))
            .unwrap_or_default();
        if missing.is_empty()
            && matches!(
                self.state,
                State::Net(NetState::Active(_, LobbyView::MissingPlugins(_)))
            )
        {
            self.plugin_fetch_state.checked_missing_plugins.clear();
            self.resume_net_lobby_after_fetch();
        } else if let State::Net(NetState::Active(_, LobbyView::MissingPlugins(cur))) =
            &mut self.state
        {
            *cur = missing.clone();
            if self.start_server_download(missing) {
                return;
            }
            self.plugin_fetch_state.modal = Some(crate::plugin_fetch::PluginFetchModal::Notice {
                message: crate::text::Text(
                    b"Installed plugin(s), but the lobby still requires additional missing plugins.".to_vec(),
                ),
            });
        }
    }

    pub(in crate::session) fn try_fallback_server_download_for_lobby(&mut self) -> bool {
        if !matches!(
            self.state,
            State::Net(NetState::Active(_, LobbyView::MissingPlugins(_)))
        ) {
            return false;
        }
        let installed = self.effective_installed_plugins();
        let missing = self
            .net_game()
            .map(|n| missing_plugins(&n.lobby.description, &installed))
            .unwrap_or_default();
        if missing.is_empty() {
            return false;
        }
        self.start_server_download(missing)
    }

    pub(in crate::session) fn resume_net_lobby_after_fetch(&mut self) {
        self.set_lobby_view(LobbyView::Lobby);
        self.describe_net_game();
        self.check_lobby_plugins();
    }

    pub(in crate::session) fn effective_installed_plugins(&self) -> Vec<Plugin> {
        let mut plugins = self.installed_plugins().to_vec();
        if self.m3_in_m2_enabled {
            plugins.extend(self.catalog.m3_virtual_plugins.iter().cloned());
        }
        plugins
    }

    pub(in crate::session) fn check_lobby_plugins(&mut self) {
        let State::Net(NetState::Active(net, LobbyView::Lobby)) = &self.state else {
            return;
        };
        if net.lobby.host {
            return;
        }
        if self.game_kind == GameKind::Myth2
            && let Err(refusal) = crate::m3_in_m2::check_m3_net_plugins(
                &net.lobby.description.plugins.0,
                self.m3_in_m2_enabled,
                self.m3_in_m2_catalog.as_ref(),
            )
        {
            let can_try_download = matches!(
                refusal,
                crate::m3_in_m2::M3VirtualRefusal::MissingPlugin { .. }
            ) && self.networking.as_ref().is_some_and(|n| n.allow_downloads)
                && net.download_url.is_some();
            if can_try_download {
                let installed = self.effective_installed_plugins();
                let missing = missing_plugins(&net.lobby.description, &installed);
                if !missing.is_empty() && net.download_tried != missing {
                    self.start_server_download(missing);
                    return;
                }
            }
            tracing::info!(?refusal, "session: Myth III mapset check failed in lobby");
            self.set_lobby_view(LobbyView::LobbyFailed(JoinFailed {
                reason: JoinFailure::InvalidGame,
                text: refusal.join_notice(),
            }));
            return;
        }
        let installed = self.effective_installed_plugins();
        let Some(net) = self.net_game() else { return };
        let description = &net.lobby.description;
        let missing = missing_plugins(description, &installed);
        if !missing.is_empty() {
            tracing::info!(
                count = missing.len(),
                "session: the game's plugins are missing"
            );
            self.missing_or_download(missing);
        } else if self.game_kind == GameKind::Myth2 && !description_valid(description) {
            let text = invalid_game_text(description, &installed);
            tracing::info!("session: the game's version doesn't match");
            self.set_lobby_view(LobbyView::LobbyFailed(JoinFailed {
                reason: JoinFailure::InvalidGame,
                text,
            }));
        }
    }

    pub(in crate::session) fn missing_or_download(&mut self, missing: Vec<Plugin>) {
        self.set_lobby_view(LobbyView::MissingPlugins(missing));
    }

    pub(in crate::session) fn download_missing_lobby_plugins(&mut self, missing: Vec<Plugin>) {
        let specs: Vec<_> = missing
            .iter()
            .map(crate::plugin_fetch::MissingPluginSpec::from_net_plugin)
            .collect();
        let all_direct_tain = !specs.is_empty()
            && specs.iter().all(|spec| {
                spec.checksum != 0
                    && spec.checksum != u32::MAX
                    && mandrake_common::plugin_registry::tain_direct_download_url(
                        &spec.display_url(),
                    )
                    .is_some()
            });
        if (!all_direct_tain || !self.plugin_fetch_state.auto_fetch)
            && self.start_server_download(missing)
        {
            return;
        }
        self.begin_plugin_resolve(
            crate::plugin_fetch::PluginFetchSource::NetLobby,
            specs,
            true,
        );
    }

    pub(in crate::session) fn start_server_download(&mut self, missing: Vec<Plugin>) -> bool {
        let allowed = self.networking.as_ref().is_some_and(|n| n.allow_downloads);
        let has_unsafe_target = missing.iter().any(|p| {
            p.checksum == 0
                || p.checksum == u32::MAX
                || (!crate::m3_in_m2::is_m3_virtual_net_plugin(p) && {
                    let decoded = mandrake_rec::mac_roman::decode(
                        mandrake_net::player_data::until_nul(&p.name),
                    );
                    mandrake_common::plugin_registry::sanitize_peer_plugin_filename(&decoded)
                        .is_err()
                })
        });
        let url = match self.net_game_mut() {
            Some(net) if allowed && !has_unsafe_target && net.download_tried != missing => net
                .download_url
                .clone()
                .filter(|u| {
                    mandrake_common::plugin_registry::is_plausible_server_downloads_base(&u.0)
                })
                .inspect(|_| {
                    net.download_tried = missing.clone();
                }),
            _ => None,
        };
        let Some(url) = url else {
            return false;
        };
        tracing::info!(
            count = missing.len(),
            url = %String::from_utf8_lossy(&url.0),
            "session: downloading the game's plugins from our server"
        );
        self.net_push(NetRequest::DownloadPlugins {
            url,
            plugins: missing.clone(),
        });
        self.set_lobby_view(LobbyView::Downloading(PluginDownload {
            plugins: missing,
            progress: Default::default(),
        }));
        true
    }

    pub(in crate::session) fn try_enter_lobby(&mut self) {
        let State::Net(NetState::Joining(joining, wait)) = &mut self.state else {
            return;
        };
        let Some(id) = joining.id else {
            return;
        };
        let Some(description) = wait.description.take() else {
            return;
        };
        let mut players = std::mem::take(&mut wait.players);
        let owner = wait.owner;
        let download_url = wait.downloads.take();
        if let Err(InvalidGame::OtherGame(theirs)) =
            mandrake_net::lobby::check_as_with_checksum(self.game_kind, &description, None)
        {
            self.join_failed(JoinFailure::InvalidGame, other_game_text(theirs));
            return;
        }
        if self.game_kind == GameKind::Tfl {
            let host_archive = mandrake_net::tfl::archive_checksum(&description);
            if host_archive != self.tfl_data[0] {
                self.join_failed(
                    JoinFailure::InvalidGame,
                    tfl_data_text(mandrake_net::tfl::DataMismatch::Archive {
                        host: host_archive,
                        ours: self.tfl_data[0],
                    }),
                );
                return;
            }
            if description.field_230 != self.tfl_data[1]
                && !self.switch_tfl_plugin(description.field_230)
            {
                self.join_failed(
                    JoinFailure::InvalidGame,
                    tfl_data_text(mandrake_net::tfl::DataMismatch::Plugin {
                        host: description.field_230,
                        ours: self.tfl_data[1],
                    }),
                );
                return;
            }
        }
        if self.game_kind == GameKind::Myth2
            && let Err(refusal) = crate::m3_in_m2::check_m3_net_plugins(
                &description.plugins.0,
                self.m3_in_m2_enabled,
                self.m3_in_m2_catalog.as_ref(),
            )
        {
            let downloadable = matches!(
                refusal,
                crate::m3_in_m2::M3VirtualRefusal::MissingPlugin { .. }
            ) && self.networking.as_ref().is_some_and(|n| n.allow_downloads)
                && download_url.is_some();
            if !downloadable {
                self.join_failed(JoinFailure::InvalidGame, refusal.join_notice());
                return;
            }
        }
        if self.game_kind == GameKind::Myth3
            && let Err(mismatch) =
                mandrake_net::m3::check_data(&description, self.m3_foundation_checksum())
        {
            self.join_failed(JoinFailure::InvalidGame, m3_data_text(mismatch));
            return;
        }
        if !players.iter().any(|p| p.net_id == id) {
            let mut me = self.our_player_data();
            me.net_id = id;
            players.push(me);
        }
        let mut lobby = Lobby {
            host: false,
            autohost: false,
            owner,
            local_id: id,
            players,
            description,
            chat: crate::net::BackLog::default(),
            locked: false,
            can_start: false,
            host_controls: false,
            details: None,
        };
        lobby.refresh();
        self.net = None;
        self.state = State::Net(NetState::Active(
            Box::new(NetGame::new(lobby, Text::default(), download_url)),
            LobbyView::Lobby,
        ));
        self.describe_net_game();
        self.check_lobby_plugins();
    }

    pub(in crate::session) fn local_plugins(&self) -> Vec<crate::chat_commands::LocalPlugin> {
        let Some(networking) = &self.networking else {
            return Vec::new();
        };
        networking
            .plugins
            .iter()
            .map(|p| crate::chat_commands::LocalPlugin {
                name: p.name.clone(),
                checksum: p.checksum,
                has_levels: self.catalog.listed_plugins.contains(&(p.checksum as i32)),
            })
            .collect()
    }
}
