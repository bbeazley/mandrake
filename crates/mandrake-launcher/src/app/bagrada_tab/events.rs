use std::ffi::OsString;

use mandrake_tag::tfl::Game;

use super::state::{BagradaChatLine, BagradaConnectionPhase};
use crate::app::LauncherApp;
use crate::bagrada_api::{
    BagradaCommand, BagradaEvent, BagradaWorkerHandle, default_device_install_name,
    delete_device_key, has_device_key, normalize_rank_server_base_url, normalize_title_slug,
};

impl LauncherApp {
    fn ensure_bagrada_worker(&mut self, ctx: Option<&egui::Context>) -> &BagradaWorkerHandle {
        if self.bagrada.worker.is_none() {
            self.bagrada.worker = Some(BagradaWorkerHandle::spawn(
                self.config_dir.clone(),
                ctx.cloned(),
            ));
        }
        self.bagrada.worker.as_ref().expect("worker initialized")
    }

    pub(in crate::app) fn ensure_bagrada_initial_refresh(&mut self, ctx: &egui::Context) {
        if self.capture.is_some() || cfg!(test) || self.bagrada.initial_refresh_done {
            return;
        }
        self.bagrada.initial_refresh_done = true;
        self.trigger_bagrada_refresh(Some(ctx), true);
    }

    pub(in crate::app) fn trigger_bagrada_refresh(
        &mut self,
        ctx: Option<&egui::Context>,
        quiet: bool,
    ) {
        if self.bagrada.refreshing_status {
            return;
        }
        self.bagrada.refreshing_status = true;
        if !quiet {
            self.bagrada.status_error = None;
        }
        let base_url = self.state.bagrada_api_base.clone();
        let worker = self.ensure_bagrada_worker(ctx);
        let _ = worker.send(BagradaCommand::RefreshStatus { base_url, quiet });
    }

    pub(in crate::app) fn set_bagrada_account_collapsed(&mut self, collapsed: bool) {
        self.bagrada.account_card_collapsed = collapsed;
        self.state.bagrada_account_collapsed = Some(collapsed);
        self.save_launcher_state();
    }

    pub(in crate::app) fn start_bagrada_link(
        &mut self,
        ctx: Option<&egui::Context>,
        auto_connect: bool,
    ) {
        self.bagrada.link_error = None;
        self.bagrada.connection_error = None;
        self.bagrada.account_card_collapsed = false;
        let base_url = self.state.bagrada_api_base.clone();
        let title = self.state.bagrada_api_title.clone();
        let device_name = default_device_install_name();
        let auto_connect_instance = auto_connect.then_some(
            self.bagrada
                .selected_instance_id
                .or(self.state.bagrada_last_instance),
        );
        let worker = self.ensure_bagrada_worker(ctx);
        let _ = worker.send(BagradaCommand::StartLink {
            base_url,
            title,
            device_name,
            auto_connect_instance,
        });
    }

    pub(in crate::app) fn cancel_bagrada_link(&mut self) {
        if let Some(worker) = &self.bagrada.worker {
            let _ = worker.send(BagradaCommand::CancelLink);
        }
        self.bagrada.link_prompt = None;
    }

    pub(in crate::app) fn connect_bagrada_room(&mut self, ctx: Option<&egui::Context>) {
        self.bagrada.connection_error = None;
        let base_url = self.state.bagrada_api_base.clone();
        let title = self.state.bagrada_api_title.clone();
        let instance_id = self
            .bagrada
            .selected_instance_id
            .or(self.state.bagrada_last_instance);
        let worker = self.ensure_bagrada_worker(ctx);
        let _ = worker.send(BagradaCommand::ConnectRoom {
            base_url,
            title,
            instance_id,
        });
    }

    pub(in crate::app) fn disconnect_bagrada_room(&mut self) {
        if let Some(worker) = &self.bagrada.worker {
            let _ = worker.send(BagradaCommand::Disconnect);
        }
        self.bagrada.connection_phase = BagradaConnectionPhase::Disconnected;
        self.bagrada.members.clear();
        self.bagrada.listings.clear();
    }

    pub(in crate::app) fn unlink_bagrada_account(&mut self) {
        let slug = self.state.bagrada_api_title.clone();
        if self.bagrada.is_session_active() {
            self.disconnect_bagrada_room();
        }
        match delete_device_key(&self.config_dir, &slug) {
            Ok(_) => {
                self.bagrada.has_linked_key = has_device_key(&self.config_dir, &slug);
                self.bagrada.connection_error = None;
                self.bagrada.link_error = None;
                self.status_notice = Some(format!("Unlinked Bagrada device key for `{slug}`."));
            }
            Err(e) => {
                self.bagrada.link_error = Some(e);
            }
        }
    }

    pub(in crate::app) fn select_bagrada_instance(&mut self, instance_id: i32) {
        self.bagrada.selected_instance_id = Some(instance_id);
        if self.state.bagrada_last_instance != Some(instance_id) {
            self.state.bagrada_last_instance = Some(instance_id);
            self.save_launcher_state();
        }
        if self.bagrada.is_session_active()
            && self.bagrada.connected_instance_id() != Some(instance_id)
            && let Some(worker) = &self.bagrada.worker
        {
            let _ = worker.send(BagradaCommand::SwitchInstance { instance_id });
        }
    }

    pub(in crate::app) fn apply_bagrada_title_slug(&mut self, raw: &str) {
        match normalize_title_slug(raw) {
            Ok(slug) => {
                let changed = slug != self.state.bagrada_api_title;
                self.state.bagrada_api_title = slug.clone();
                self.bagrada.title_slug_input = slug.clone();
                self.bagrada.settings_error = None;
                self.bagrada.has_linked_key = has_device_key(&self.config_dir, &slug);
                if changed {
                    if self.bagrada.is_session_active() {
                        self.disconnect_bagrada_room();
                    }
                    self.cancel_bagrada_link();
                    self.save_launcher_state();
                }
            }
            Err(err) => {
                self.bagrada.settings_error = Some(err);
            }
        }
    }

    pub(in crate::app) fn apply_bagrada_base_url(
        &mut self,
        raw: &str,
        ctx: Option<&egui::Context>,
    ) {
        match normalize_rank_server_base_url(raw) {
            Ok((clean, _)) => {
                let changed = clean != self.state.bagrada_api_base;
                self.state.bagrada_api_base = clean.clone();
                self.bagrada.base_url_input = clean;
                self.bagrada.settings_error = None;
                if changed {
                    if self.bagrada.is_session_active() {
                        self.disconnect_bagrada_room();
                    }
                    self.cancel_bagrada_link();
                    self.save_launcher_state();
                    if !cfg!(test) && self.capture.is_none() {
                        self.trigger_bagrada_refresh(ctx, false);
                    }
                }
            }
            Err(err) => {
                self.bagrada.settings_error = Some(err.to_string());
            }
        }
    }

    pub(in crate::app) fn send_bagrada_chat_input(&mut self) {
        if !self.bagrada.is_connected() {
            return;
        }
        let raw = self.bagrada.chat_input.trim().to_owned();
        if raw.is_empty() {
            return;
        }
        let Some(worker) = &self.bagrada.worker else {
            return;
        };
        if self.bagrada.whisper_mode
            && let Some(target_uid) = self.bagrada.selected_member_id
        {
            let to_name = self
                .bagrada
                .member_name(target_uid)
                .unwrap_or("Player")
                .to_owned();
            let _ = worker.send(BagradaCommand::SendWhisper {
                to: target_uid,
                to_name,
                text: raw,
            });
        } else {
            let target = self.bagrada.selected_member_id;
            let _ = worker.send(BagradaCommand::SendChat { text: raw, target });
        }
        self.bagrada.chat_input.clear();
        self.bagrada.refocus_chat_input = true;
    }

    pub(in crate::app) fn launch_bagrada_metaserver_game(
        &mut self,
        ctx: &egui::Context,
        target_game: Game,
        session_args: &[OsString],
    ) {
        if let Err(reason) = self.can_play_game(target_game) {
            self.error_notice = Some(reason);
            return;
        }
        if self.state.game != target_game {
            if self.state.preset.custom_name().is_some()
                && self.per_map_is_dirty()
                && !self.save_per_map_edits()
            {
                return;
            }
            self.select_game(target_game);
        }
        self.trigger_play_with_session_args(ctx, session_args);
    }

    pub(in crate::app) fn poll_bagrada_events(&mut self) {
        let mut drained = Vec::new();
        if let Some(worker) = &self.bagrada.worker {
            while let Some(ev) = worker.try_recv() {
                drained.push(ev);
            }
        }
        for ev in drained {
            self.apply_bagrada_event(ev);
        }
    }

    pub(in crate::app) fn apply_bagrada_event(&mut self, ev: BagradaEvent) {
        match ev {
            BagradaEvent::StatusUpdated {
                mut instances,
                titles,
            } => {
                self.bagrada.refreshing_status = false;
                self.bagrada.status_error = None;
                instances.sort_by_key(|i| i.instance_id);
                if let Some(approved) = titles {
                    self.bagrada.approved_titles = approved;
                }
                let current_sel = self.bagrada.selected_instance_id;
                let connected_inst = self.bagrada.connected_instance_id();
                let keep_current = current_sel.is_some_and(|sel| {
                    connected_inst == Some(sel) || instances.iter().any(|i| i.instance_id == sel)
                });
                if !keep_current {
                    let preferred = self
                        .state
                        .bagrada_last_instance
                        .filter(|&id| instances.iter().any(|i| i.instance_id == id))
                        .or_else(|| {
                            instances
                                .iter()
                                .max_by_key(|i| {
                                    (
                                        i.has_api_url(),
                                        i.primary_room().map_or(0, |r| r.player_count),
                                    )
                                })
                                .map(|i| i.instance_id)
                        });
                    self.bagrada.selected_instance_id = preferred;
                }
                self.bagrada.instances = instances;
            }
            BagradaEvent::StatusError { message, quiet } => {
                self.bagrada.refreshing_status = false;
                self.bagrada.status_error = Some(message.clone());
                let _ = quiet;
            }
            BagradaEvent::LinkStarted { title, prompt } => {
                self.bagrada.link_prompt = Some((title, prompt));
                self.bagrada.link_error = None;
                self.bagrada.account_card_collapsed = false;
            }
            BagradaEvent::LinkSucceeded { title, user_id, .. } => {
                self.bagrada.link_prompt = None;
                self.bagrada.link_error = None;
                self.bagrada.has_linked_key =
                    has_device_key(&self.config_dir, &self.state.bagrada_api_title);
                self.set_bagrada_account_collapsed(true);
                self.status_notice = Some(format!(
                    "Linked Bagrada account (#{user_id}) for `{title}`."
                ));
            }
            BagradaEvent::LinkCancelled => {
                self.bagrada.link_prompt = None;
            }
            BagradaEvent::LinkFailed(err) => {
                self.bagrada.link_prompt = None;
                self.bagrada.link_error = Some(err);
                self.bagrada.account_card_collapsed = false;
                self.bagrada.force_open_api_settings = true;
            }
            BagradaEvent::Connecting { instance_id } => {
                self.bagrada.connection_phase = BagradaConnectionPhase::Connecting { instance_id };
                self.bagrada.connection_error = None;
            }
            BagradaEvent::Connected {
                instance_id,
                room,
                you,
                companion,
            } => {
                self.bagrada.members.clear();
                self.bagrada.listings.clear();
                self.bagrada.selected_instance_id = Some(instance_id);
                if self.state.bagrada_last_instance != Some(instance_id) {
                    self.state.bagrada_last_instance = Some(instance_id);
                    self.save_launcher_state();
                }
                self.bagrada.connection_error = None;
                self.bagrada.connection_phase = BagradaConnectionPhase::Connected {
                    instance_id,
                    room,
                    you,
                    companion,
                };
            }
            BagradaEvent::RoomSnapshot { members, listings } => {
                self.bagrada.members = members;
                self.bagrada.sort_members();
                self.bagrada.listings = listings;
                self.bagrada.sort_listings();
                if let Some(sel_uid) = self.bagrada.selected_member_id
                    && !self.bagrada.members.iter().any(|m| m.user_id == sel_uid)
                {
                    self.bagrada.selected_member_id = None;
                    self.bagrada.whisper_mode = false;
                }
            }
            BagradaEvent::MemberUpsert(member) => {
                if let Some(existing) = self
                    .bagrada
                    .members
                    .iter_mut()
                    .find(|m| m.user_id == member.user_id)
                {
                    *existing = member;
                } else {
                    self.bagrada.members.push(member);
                }
                self.bagrada.sort_members();
            }
            BagradaEvent::MemberLeave { user_id } => {
                self.bagrada.members.retain(|m| m.user_id != user_id);
                if self.bagrada.selected_member_id == Some(user_id) {
                    self.bagrada.selected_member_id = None;
                    self.bagrada.whisper_mode = false;
                }
            }
            BagradaEvent::YouUpdated { member, companion } => {
                if let BagradaConnectionPhase::Connected {
                    you,
                    companion: comp,
                    ..
                } = &mut self.bagrada.connection_phase
                {
                    *you = member;
                    *comp = companion;
                }
            }
            BagradaEvent::ChatReceived { from, name, text } => {
                self.bagrada
                    .push_chat_line(BagradaChatLine::Chat { from, name, text });
            }
            BagradaEvent::WhisperReceived { from, name, text } => {
                self.bagrada
                    .push_chat_line(BagradaChatLine::WhisperIn { from, name, text });
            }
            BagradaEvent::WhisperSent { to, to_name, text } => {
                self.bagrada
                    .push_chat_line(BagradaChatLine::WhisperOut { to, to_name, text });
            }
            BagradaEvent::NoticeReceived { text } => {
                self.bagrada.push_chat_line(BagradaChatLine::Notice {
                    text,
                    is_error: false,
                });
            }
            BagradaEvent::ListingUpsert(listing) => {
                if let Some(existing) = self
                    .bagrada
                    .listings
                    .iter_mut()
                    .find(|l| l.host == listing.host)
                {
                    *existing = listing;
                } else {
                    self.bagrada.listings.push(listing);
                }
                self.bagrada.sort_listings();
            }
            BagradaEvent::ListingRemove { host } => {
                self.bagrada.listings.retain(|l| l.host != host);
            }
            BagradaEvent::ServerError { code, message } => {
                self.bagrada.push_chat_line(BagradaChatLine::Notice {
                    text: format!("[{code}] {message}"),
                    is_error: true,
                });
            }
            BagradaEvent::Reconnecting { in_seconds, reason } => {
                self.bagrada.connection_phase =
                    BagradaConnectionPhase::Reconnecting { in_seconds, reason };
            }
            BagradaEvent::KeyRevoked { title, message } => {
                let _ = title;
                self.bagrada.connection_phase = BagradaConnectionPhase::Disconnected;
                self.bagrada.members.clear();
                self.bagrada.listings.clear();
                self.bagrada.selected_member_id = None;
                self.bagrada.whisper_mode = false;
                self.bagrada.has_linked_key =
                    has_device_key(&self.config_dir, &self.state.bagrada_api_title);
                self.bagrada.connection_error = Some(message);
                self.bagrada.account_card_collapsed = false;
            }
            BagradaEvent::Disconnected { reason, .. } => {
                self.bagrada.connection_phase = BagradaConnectionPhase::Disconnected;
                self.bagrada.members.clear();
                self.bagrada.listings.clear();
                self.bagrada.selected_member_id = None;
                self.bagrada.whisper_mode = false;
                if reason.is_some() {
                    self.bagrada.account_card_collapsed = false;
                }
                self.bagrada.connection_error = reason;
            }
        }
    }
}
