use super::*;

pub(crate) trait WindowFrontEnd: FrontEnd + DrawInterface {
    fn frame_with_metaserver(
        &mut self,
        screen: &Screen<'_>,
        _metaserver: Option<&mandrake_session::MetaserverScreen<'_>>,
        input: &FrameInput<'_>,
    ) -> mandrake_dialogs::MetaserverFrameOutput {
        let base = self.frame(screen, input);
        mandrake_dialogs::MetaserverFrameOutput {
            actions: base.actions,
            metaserver_actions: Vec::new(),
            sounds: base.sounds,
            clicked_urls: Vec::new(),
        }
    }

    fn frame_with_metaserver_and_fetch(
        &mut self,
        screen: &Screen<'_>,
        metaserver: Option<&mandrake_session::MetaserverScreen<'_>>,
        _plugin_fetch: Option<&mandrake_session::plugin_fetch::PluginFetchModal>,
        input: &FrameInput<'_>,
    ) -> mandrake_dialogs::MetaserverFrameOutput {
        self.frame_with_metaserver(screen, metaserver, input)
    }

    fn invalidate_plugin_art_cache(&mut self) {}

    fn font(&self) -> Option<&mandrake_tag::font::FontFamily> {
        None
    }

    fn locale(&self) -> Option<&mandrake_tag::font::TextLocale> {
        None
    }

    fn has_active_text_input(&self) -> bool {
        false
    }

    fn set_metaserver_settings(&mut self, _settings: Option<mandrake_session::MetaserverSettings>) {
    }

    fn set_metaserver_host_port(&mut self, _port: u16) {}

    fn set_metaserver_game_name(&mut self, _name: mandrake_session::Text) {}

    fn reload_metaserver_tags(
        &mut self,
        _game_dir: &Path,
        _interface: Option<&str>,
        _metaserver: Option<&str>,
        _seed: u32,
    ) -> anyhow::Result<()> {
        Ok(())
    }
}

pub(super) fn build_dialog_resources(
    game_dir: &Path,
    mut interface: Option<&str>,
    metaserver: Option<&str>,
    seed: u32,
    art_cache_gen: Arc<AtomicU64>,
) -> anyhow::Result<mandrake_dialogs::resources::Resources> {
    let mut files = dialog_tag_files_with_metaserver(game_dir, interface, metaserver);
    if !files.missing_plugins.is_empty() {
        warn!(
            "menus: {:?} isn't installed in {}: using the stock art",
            files.missing_plugins,
            game_dir.display()
        );
        interface = None;
        files = dialog_tag_files_with_metaserver(game_dir, None, metaserver);
    }
    if !files.complete() {
        return Err(crate::IncompleteGameDataError::from_tag_files(game_dir, &files).into());
    }
    let game_dir = game_dir.to_path_buf();
    let interface_plugin = interface.map(str::to_owned);
    let metaserver_plugin = metaserver.map(str::to_owned);
    let art_cache: std::cell::RefCell<Option<(u64, Vec<String>, TagLookup)>> =
        std::cell::RefCell::new(None);
    let mut res = mandrake_dialogs::resources::Resources::new(TagLookup::open(&files));
    res.set_random_seed(seed);
    res.set_campaign_art(Box::new(move |plugins, id| {
        campaign_art(
            &game_dir,
            &art_cache,
            art_cache_gen.load(Ordering::Acquire),
            interface_plugin.as_deref(),
            metaserver_plugin.as_deref(),
            plugins,
            id,
        )
    }));
    Ok(res)
}

pub(super) fn engine_front_end(
    game_dir: &Path,
    config: InterfaceConfig,
    ui_filter: Option<InterfaceFilter>,
    metaserver: Option<&str>,
    seed: u32,
) -> anyhow::Result<Box<dyn WindowFrontEnd>> {
    let art_cache_gen = Arc::new(AtomicU64::new(0));
    let res = build_dialog_resources(
        game_dir,
        config.menu_art.plugin_name(),
        metaserver,
        seed,
        Arc::clone(&art_cache_gen),
    )?;
    let filter = ui_filter.unwrap_or_else(|| config.menu_filter.into());
    Ok(Box::new(DialogsWindow::new(
        EngineDialogs::with_resources(res).with_menu_filter(filter),
        art_cache_gen,
    )))
}

pub(super) struct DialogsWindow {
    dialogs: EngineDialogs,
    gpu: Option<InterfacePresenter>,
    art_cache_gen: Arc<AtomicU64>,
}

impl DialogsWindow {
    fn new(dialogs: EngineDialogs, art_cache_gen: Arc<AtomicU64>) -> Self {
        Self {
            dialogs,
            gpu: None,
            art_cache_gen,
        }
    }
}

impl FrontEnd for DialogsWindow {
    fn frame(
        &mut self,
        screen: &Screen<'_>,
        input: &FrameInput<'_>,
    ) -> mandrake_session::FrameOutput {
        self.dialogs.frame(screen, input)
    }

    fn modeless_rect(&self) -> Option<[i32; 4]> {
        self.dialogs.modeless_rect()
    }
}

impl DrawInterface for DialogsWindow {
    fn draw(&mut self, frame: &mut InterfaceFrame<'_>) {
        let gpu = self
            .gpu
            .get_or_insert_with(|| InterfacePresenter::new(frame));
        let filter = self.dialogs.menu_filter();
        gpu.draw(frame, self.dialogs.picture(frame.size), filter);
    }
}

impl WindowFrontEnd for DialogsWindow {
    fn frame_with_metaserver(
        &mut self,
        screen: &Screen<'_>,
        metaserver: Option<&mandrake_session::MetaserverScreen<'_>>,
        input: &FrameInput<'_>,
    ) -> mandrake_dialogs::MetaserverFrameOutput {
        self.dialogs
            .frame_with_metaserver(screen, metaserver, input)
    }

    fn frame_with_metaserver_and_fetch(
        &mut self,
        screen: &Screen<'_>,
        metaserver: Option<&mandrake_session::MetaserverScreen<'_>>,
        plugin_fetch: Option<&mandrake_session::plugin_fetch::PluginFetchModal>,
        input: &FrameInput<'_>,
    ) -> mandrake_dialogs::MetaserverFrameOutput {
        self.dialogs
            .frame_with_metaserver_and_fetch(screen, metaserver, plugin_fetch, input)
    }

    fn invalidate_plugin_art_cache(&mut self) {
        self.art_cache_gen.fetch_add(1, Ordering::Release);
        self.dialogs.invalidate_plugin_art_cache();
    }

    fn font(&self) -> Option<&mandrake_tag::font::FontFamily> {
        self.dialogs.font(0).map(|f| &**f)
    }

    fn locale(&self) -> Option<&mandrake_tag::font::TextLocale> {
        Some(self.dialogs.locale())
    }

    fn has_active_text_input(&self) -> bool {
        self.dialogs
            .stack()
            .top()
            .filter(|d| d.is_panel_visible())
            .is_some_and(|d| {
                let focus = d.focus();
                focus >= 0
                    && d.control(focus)
                        .is_some_and(|c| c.item.live() && c.edit().is_some())
            })
    }

    fn set_metaserver_settings(&mut self, settings: Option<mandrake_session::MetaserverSettings>) {
        self.dialogs.set_metaserver_settings(settings);
    }

    fn set_metaserver_host_port(&mut self, port: u16) {
        self.dialogs.set_metaserver_host_port(port);
    }

    fn set_metaserver_game_name(&mut self, name: mandrake_session::Text) {
        self.dialogs.set_metaserver_game_name(name);
    }

    fn reload_metaserver_tags(
        &mut self,
        game_dir: &Path,
        interface: Option<&str>,
        metaserver: Option<&str>,
        seed: u32,
    ) -> anyhow::Result<()> {
        self.art_cache_gen.fetch_add(1, Ordering::Release);
        let res = build_dialog_resources(
            game_dir,
            interface,
            metaserver,
            seed,
            Arc::clone(&self.art_cache_gen),
        )?;
        self.dialogs.reload_resources(res);
        Ok(())
    }
}

pub(super) fn campaign_art(
    game_dir: &Path,
    cache: &std::cell::RefCell<Option<(u64, Vec<String>, TagLookup)>>,
    generation: u64,
    interface: Option<&str>,
    metaserver: Option<&str>,
    plugins: &[String],
    id: FourCC,
) -> Option<Vec<u8>> {
    let mut cached = cache.borrow_mut();
    let matches = cached
        .as_ref()
        .is_some_and(|(gen_id, keys, _)| *gen_id == generation && keys.as_slice() == plugins);
    if !matches {
        let names: Vec<&str> = plugins.iter().map(String::as_str).collect();
        *cached = Some((
            generation,
            plugins.to_vec(),
            TagLookup::open(&engine_interface_tag_files_with_options(
                game_dir, &names, interface, metaserver,
            )),
        ));
    }
    cached.as_ref()?.2.get(FourCC(*b".256"), id)
}

pub(super) fn build_menu_tags_and_catalog(
    game_dir: &Path,
    metaserver: Option<&str>,
    disabled_plugins: &[String],
) -> (CampaignTags, Catalog) {
    let all_tags = CampaignTags::open_with_options(game_dir, metaserver, &[]);
    let catalog = if disabled_plugins.is_empty() {
        Catalog::from_tags(&all_tags)
    } else {
        let visible_tags = CampaignTags::open_with_options(game_dir, metaserver, disabled_plugins);
        Catalog::from_tags(&visible_tags)
    };
    (all_tags, catalog)
}

pub(super) fn log_menu_action(action: &Action) {
    match action {
        Action::HostGame { port, .. } => debug!("menu: HostGame {{ port: {port}, .. }}"),
        Action::JoinByAddress { .. } => debug!("menu: JoinByAddress {{ .. }}"),
        Action::JoinLanGame { .. } => debug!("menu: JoinLanGame {{ .. }}"),
        Action::SetGamePassword(_) => debug!("menu: SetGamePassword(<REDACTED>)"),
        other => debug!("menu: {other:?}"),
    }
}

pub(super) fn log_metaserver_action(action: &mandrake_session::MetaserverAction) {
    use mandrake_session::MetaserverAction;
    match action {
        MetaserverAction::UpdateLogin {
            save_password,
            update_appearance,
            ..
        } => debug!(
            "menu: metaserver UpdateLogin {{ save_password: {save_password}, update_appearance: {update_appearance}, .. }}"
        ),
        MetaserverAction::Connect {
            guest,
            save_password,
            update_appearance,
            ..
        } => debug!(
            "menu: metaserver Connect {{ guest: {guest}, save_password: {save_password}, update_appearance: {update_appearance}, .. }}"
        ),
        MetaserverAction::ConnectTransient {
            guest,
            update_appearance,
            ..
        } => debug!(
            "menu: metaserver ConnectTransient {{ guest: {guest}, update_appearance: {update_appearance}, .. }}"
        ),
        MetaserverAction::HostGame { port, autohost, .. } => {
            debug!("menu: metaserver HostGame {{ port: {port}, autohost: {autohost}, .. }}")
        }
        MetaserverAction::SubmitGamePassword(_) => {
            debug!("menu: metaserver SubmitGamePassword(<REDACTED>)")
        }
        other => debug!("menu: metaserver {other:?}"),
    }
}

pub(super) fn answer_to_unbuilt_screen(screen: &Screen<'_>) -> Option<Action> {
    match screen {
        Screen::CampaignEnd(_) => Some(Action::NarrationDone),
        _ => None,
    }
}
