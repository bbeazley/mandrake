use mandrake_session::metaserver::DEFAULT_METASERVER_HOST;
use mandrake_session::{MetaserverAction, MetaserverSettings, Text};

use crate::core::Dialog;

pub(crate) const LOGIN_LENGTH: usize = 31;
pub(crate) const PASSWORD_LENGTH: usize = 15;
pub(crate) const SERVER_HOST_LENGTH: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LoginFieldsIds {
    pub login: i16,
    pub password: i16,
    pub save_password: i16,
    pub update_appearance: i16,
    pub server_host: Option<i16>,
}

impl LoginFieldsIds {
    pub const fn nesp(
        login: i16,
        password: i16,
        save_password: i16,
        update_appearance: i16,
    ) -> Self {
        Self {
            login,
            password,
            save_password,
            update_appearance,
            server_host: None,
        }
    }

    pub const fn with_server_host(
        login: i16,
        password: i16,
        save_password: i16,
        update_appearance: i16,
        server_host: i16,
    ) -> Self {
        Self {
            login,
            password,
            save_password,
            update_appearance,
            server_host: Some(server_host),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LoginFieldsState {
    pub login: Vec<u8>,
    pub password: Vec<u8>,
    pub save_password: bool,
    pub update_appearance: bool,
    pub server_host: Vec<u8>,
}

impl LoginFieldsState {
    pub fn from_settings(settings: &MetaserverSettings, include_server_host: bool) -> Self {
        let server_host = if include_server_host {
            settings
                .host_override
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(DEFAULT_METASERVER_HOST)
                .as_bytes()
                .to_vec()
        } else {
            Vec::new()
        };
        Self {
            login: settings.login.0[..settings.login.0.len().min(LOGIN_LENGTH)].to_vec(),
            password: if settings.save_password {
                let pw = settings.password_plaintext();
                pw[..pw.len().min(PASSWORD_LENGTH)].to_vec()
            } else {
                Vec::new()
            },
            save_password: settings.save_password,
            update_appearance: settings.update_appearance,
            server_host,
        }
    }

    pub fn read(dialog: &Dialog, ids: LoginFieldsIds) -> Self {
        let login = dialog.edit_text_slice(ids.login);
        let password = dialog.edit_text_slice(ids.password);
        let server_host = ids.server_host.map_or_else(Vec::new, |id| {
            let raw = dialog.edit_text_slice(id);
            raw[..raw.len().min(SERVER_HOST_LENGTH)].to_vec()
        });
        Self {
            login: login[..login.len().min(LOGIN_LENGTH)].to_vec(),
            password: password[..password.len().min(PASSWORD_LENGTH)].to_vec(),
            save_password: dialog.is_checked(ids.save_password),
            update_appearance: dialog.is_checked(ids.update_appearance),
            server_host,
        }
    }

    pub fn apply_to_dialog(&self, dialog: &mut Dialog, ids: LoginFieldsIds) {
        dialog.set_edit_text(ids.login, &self.login);
        dialog.set_edit_text(ids.password, &self.password);
        dialog.set_checked(ids.save_password, self.save_password);
        dialog.set_checked(ids.update_appearance, self.update_appearance);
        if let Some(server_id) = ids.server_host {
            dialog.set_edit_text(server_id, &self.server_host);
        }
    }

    pub fn apply_settings_to_dialog(
        dialog: &mut Dialog,
        settings: &MetaserverSettings,
        ids: LoginFieldsIds,
    ) {
        let seeded = Self::from_settings(settings, ids.server_host.is_some());
        seeded.apply_to_dialog(dialog, ids);
    }

    pub fn update_login_button(
        dialog: &mut Dialog,
        ids: LoginFieldsIds,
        ok_button: i16,
        enabled: bool,
        login_caption: &[u8],
        guest_caption: &[u8],
    ) {
        let has_login = !dialog.edit_text_slice(ids.login).is_empty();
        let caption = if has_login {
            login_caption
        } else {
            guest_caption
        };
        dialog.set_button_caption_if_changed(ok_button, caption);
        dialog.set_enabled_if(ids.save_password, enabled && has_login);
    }

    pub fn normalized_host_override(&self) -> Option<String> {
        let text = String::from_utf8_lossy(&self.server_host);
        let trimmed = text.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(DEFAULT_METASERVER_HOST) {
            None
        } else {
            Some(trimmed.to_owned())
        }
    }

    pub fn sync_changes(
        &mut self,
        next: Self,
        track_host_override: bool,
        out: &mut Vec<MetaserverAction>,
    ) {
        if next == *self {
            return;
        }
        if track_host_override {
            let prev_host = self.normalized_host_override();
            let next_host = next.normalized_host_override();
            if next_host != prev_host {
                out.push(MetaserverAction::SetHostOverride(next_host));
            }
        }
        if next.login != self.login
            || next.password != self.password
            || next.save_password != self.save_password
            || next.update_appearance != self.update_appearance
        {
            out.push(MetaserverAction::UpdateLogin {
                login: Text(next.login.clone()),
                password: Some(Text(next.password.clone())),
                save_password: next.save_password,
                update_appearance: next.update_appearance,
            });
        }
        *self = next;
    }

    pub fn emit_connect(
        &mut self,
        next: Self,
        track_host_override: bool,
        out: &mut Vec<MetaserverAction>,
    ) {
        if track_host_override {
            let prev_host = self.normalized_host_override();
            let next_host = next.normalized_host_override();
            if next_host != prev_host {
                out.push(MetaserverAction::SetHostOverride(next_host));
            }
        }
        let guest = next.login.is_empty();
        *self = next.clone();
        out.push(MetaserverAction::Connect {
            login: Text(next.login),
            password: Text(next.password),
            guest,
            save_password: next.save_password && !guest,
            update_appearance: next.update_appearance,
        });
    }
}
