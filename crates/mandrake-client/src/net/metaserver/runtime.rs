use std::path::Path;

use mandrake_session::metaserver::{MetaserverRequest, MetaserverSettings};
use mandrake_session::metaserver_scoring::MetaserverRecordingStream;
use mandrake_session::{Action, MetaserverAction, Session, Text};

use super::{
    MetaserverConnection, MetaserverDrainState, ShellMetaserverRequest,
    build_metaserver_startup_target, dispatch_common_metaserver_request,
    resolve_shared_m2_metaserver_host, resolve_startup_connect_action,
};
use crate::args::Args;

pub const MAX_METASERVER_DRAIN_PASSES: usize = 8;

#[derive(Debug, Clone, Default)]
pub struct StartupFlow {
    pending_join_lobby: Option<(Text, Text)>,
    pending_metaserver_startup: Option<Option<MetaserverAction>>,
}

impl StartupFlow {
    pub fn suppresses_auto_server_or_intro(args: &Args) -> bool {
        args.metaserver_startup_requested() || args.interactive_join_address().is_some()
    }

    pub fn join_lobby_from_args(args: &Args) -> Option<(Text, Text)> {
        args.interactive_join_address().map(|addr| {
            let password = args
                .net_password
                .as_deref()
                .map(|p| Text(p.as_bytes().to_vec()))
                .unwrap_or_default();
            (Text(addr.as_bytes().to_vec()), password)
        })
    }

    pub fn prepare_metaserver_startup(
        args: &Args,
        session: &mut Session,
        metaserver_settings: &MetaserverSettings,
        default_game_name: Text,
        default_port: u16,
        shared_m2_ms: Option<(&MetaserverSettings, &str)>,
    ) -> Option<Option<MetaserverAction>> {
        if !args.metaserver_startup_requested() {
            return None;
        }
        let target = build_metaserver_startup_target(args, default_game_name, default_port);
        session.set_metaserver_startup_target(target);
        let active_host = session
            .metaserver_config()
            .map(|c| c.active_endpoint().0)
            .unwrap_or_default();
        Some(resolve_startup_connect_action(
            args,
            metaserver_settings,
            &active_host,
            shared_m2_ms,
        ))
    }

    pub fn arm(
        args: &Args,
        session: &mut Session,
        metaserver_settings: &MetaserverSettings,
        default_game_name: Text,
        default_port: u16,
        net_profile_path: Option<&Path>,
    ) -> Self {
        let pending_join_lobby = Self::join_lobby_from_args(args);
        let shared_m2 =
            load_shared_m2_metaserver_fallback(args, metaserver_settings, net_profile_path);
        let pending_metaserver_startup = Self::prepare_metaserver_startup(
            args,
            session,
            metaserver_settings,
            default_game_name,
            default_port,
            shared_m2.as_ref().map(|(ms, h)| (ms, h.as_str())),
        );
        Self {
            pending_join_lobby,
            pending_metaserver_startup,
        }
    }

    pub fn dispatch_pending_session(&mut self, session: &mut Session) -> bool {
        if let Some((address, password)) = self.pending_join_lobby.take() {
            session.act(Action::JoinByAddress { address, password });
            false
        } else if let Some(connect_action) = self.pending_metaserver_startup.take() {
            session.act(Action::Multiplayer);
            if let Some(action) = connect_action {
                session.metaserver_action(action);
            }
            true
        } else {
            false
        }
    }
}

pub fn load_shared_m2_metaserver_fallback(
    args: &Args,
    metaserver_settings: &MetaserverSettings,
    net_profile_path: Option<&Path>,
) -> Option<(MetaserverSettings, String)> {
    if !args.metaserver_startup_requested()
        || !metaserver_settings.login.0.is_empty()
        || args.metaserver_guest
    {
        return None;
    }
    let m2_dir = Some(mandrake_common::data_dirs::myth2_dir()).filter(|d| d.join("tags").is_dir());
    let persist = crate::conf::persist_imported_profile(args.conf.as_deref(), args.is_headless());
    let loaded = match net_profile_path {
        Some(p) if crate::settings::user_net_profile_path().as_deref() == Some(p) => {
            crate::settings::load_user_metaserver_settings_with_persist(m2_dir.as_deref(), persist)
                .ok()
        }
        Some(p) => crate::settings::load_metaserver_settings(p).ok(),
        None => None,
    }?;
    let host = resolve_shared_m2_metaserver_host(&loaded, m2_dir.as_deref());
    Some((loaded, host))
}

pub struct MenuMetaserverRuntime<'a> {
    pub conn: &'a mut MetaserverConnection,
    pub active_game_id: &'a mut u32,
    pub user_id: &'a mut u32,
    pub score_reported_for_match: &'a mut bool,
    pub recording_stream: Option<&'a mut MetaserverRecordingStream>,
    pub log_prefix: &'static str,
}

impl MenuMetaserverRuntime<'_> {
    pub fn drain_session_requests(
        &mut self,
        session: &mut Session,
        mut on_special: impl FnMut(ShellMetaserverRequest),
    ) {
        self.drain_requests_with(
            || Some(session.drain_metaserver_requests()),
            &mut on_special,
        );
    }

    pub fn drain_requests_with(
        &mut self,
        mut next_batch: impl FnMut() -> Option<Vec<MetaserverRequest>>,
        mut on_special: impl FnMut(ShellMetaserverRequest),
    ) {
        for _ in 0..MAX_METASERVER_DRAIN_PASSES {
            let Some(requests) = next_batch() else {
                break;
            };
            if requests.is_empty() {
                break;
            }
            for req in requests {
                let special = dispatch_common_metaserver_request(
                    MetaserverDrainState {
                        conn: self.conn,
                        active_game_id: self.active_game_id,
                        user_id: self.user_id,
                        score_reported_for_match: self.score_reported_for_match,
                        recording_stream: self.recording_stream.as_deref_mut(),
                        log_prefix: self.log_prefix,
                    },
                    req,
                );
                if let Some(special) = special {
                    on_special(special);
                }
            }
        }
    }
}
