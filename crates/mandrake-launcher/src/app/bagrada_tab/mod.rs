mod account_card;
mod chat_card;
mod events;
mod games_card;
mod rooms_card;
mod state;

pub(super) use state::BagradaTabState;

use super::LauncherApp;

impl LauncherApp {
    pub(super) fn render_bagrada_tab(&mut self, ui: &mut egui::Ui) {
        self.render_bagrada_rooms_card(ui);
        ui.add_space(10.0);
        self.render_bagrada_account_card(ui);
        ui.add_space(10.0);
        self.render_bagrada_games_card(ui);
        ui.add_space(10.0);
        self.render_bagrada_members_and_chat_card(ui);
    }
}
