use super::*;

pub(super) fn read_progress(path: Option<&Path>, game_dir: &Path) -> (Progress, bool) {
    let saved = match path {
        Some(path) => settings::load_progress(path, game_dir),
        None => Ok(SavedProgress::None),
    };
    let read = match saved {
        Ok(SavedProgress::Own(text)) => Progress::from_text(&text),
        Ok(SavedProgress::GamePreferences(bytes)) => Progress::import_game2(&bytes),
        Ok(SavedProgress::None) => Ok(Progress::default()),
        Err(e) => Err(e),
    };
    match read {
        Ok(progress) => (progress, path.is_some()),
        Err(e) => {
            warn!("progress: {e}; starting fresh, and it won't be saved over");
            (Progress::default(), false)
        }
    }
}

pub(super) fn walk_to_level(
    session: &mut Session,
    mesh: FourCC,
    difficulty: i16,
) -> anyhow::Result<()> {
    if mesh == mandrake_session::rules::TUTORIAL {
        session.act(Action::Tutorial);
        return Ok(());
    }
    session.act(Action::NewGame {
        all_levels: true,
        include_secret: true,
    });
    let campaigns = match session.screen() {
        Screen::NewGame(new_game) => new_game.campaigns.len(),
        _ => 0,
    };
    for index in 0..campaigns {
        session.act(Action::ChooseCampaign {
            index,
            all_levels: true,
            include_secret: true,
        });
        let listed = matches!(session.screen(), Screen::NewGame(new_game)
            if new_game.levels.iter().any(|l| l.mesh == mesh && l.selectable));
        if listed {
            session.act(Action::ChooseLevel(mesh));
            session.act(Action::ChooseDifficulty(difficulty));
            session.act(Action::StartLevel);
            return Ok(());
        }
    }
    anyhow::bail!("--session: no campaign lists mesh {}", mesh.as_str())
}

pub(super) fn walk_to_film(menu: &mut Menu, film: &Path) -> anyhow::Result<()> {
    let wanted = film
        .file_name()
        .ok_or_else(|| anyhow::anyhow!("--replay {film:?} has no file name"))?
        .to_string_lossy()
        .as_bytes()
        .to_vec();
    menu.session.act(Action::OpenFilms);
    if menu.session.take_requests().contains(&Request::ListFilms) {
        menu.list_films();
    }
    let row = match menu.session.screen() {
        Screen::Films(_) => menu
            .tags
            .as_ref()
            .map(|tags| mandrake_session::films::list_folder(&menu.game_dir, tags))
            .and_then(|folder| folder.films.iter().position(|f| f.file_name == wanted)),
        _ => None,
    };
    let Some(row) = row else {
        anyhow::bail!(
            "--session: no film {film:?} in {}",
            menu.game_dir
                .join(mandrake_session::films::FOLDER)
                .display()
        );
    };
    menu.session.act(Action::ChooseFilm(row));
    menu.session.act(Action::ViewFilm);
    if !matches!(menu.session.screen(), Screen::Loading(_)) {
        anyhow::bail!("--session: film {film:?} can't be played");
    }
    Ok(())
}

pub(super) fn walk_to_save(menu: &mut Menu, save: &Path) -> anyhow::Result<()> {
    let wanted = save
        .file_name()
        .ok_or_else(|| anyhow::anyhow!("--replay {save:?} has no file name"))?
        .to_string_lossy()
        .as_bytes()
        .to_vec();
    menu.session.act(Action::OpenSavedGames);
    if menu.session.take_requests().contains(&Request::ListSaves) {
        menu.list_saves();
    }
    let row = match menu.session.screen() {
        Screen::SavedGames(saves) => saves.names.iter().position(|n| n.0 == wanted),
        _ => None,
    };
    let Some(row) = row else {
        anyhow::bail!(
            "--session: no save {save:?} in {}",
            menu.game_dir
                .join(mandrake_session::saves::FOLDER)
                .display()
        );
    };
    menu.session.act(Action::ChooseSave(row));
    menu.session.act(Action::OpenSave);
    if !matches!(menu.session.screen(), Screen::Loading(_)) {
        anyhow::bail!("--session: save {save:?} can't be loaded");
    }
    Ok(())
}

pub(super) fn is_saved_game(path: &Path) -> bool {
    let mut head = [0u8; 40];
    crate::game_files::open(path)
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head))
        .is_ok_and(|()| mandrake_session::saves::is_save(&head))
}

impl Menu {
    pub(crate) fn for_budget(
        args: &Args,
        mesh: FourCC,
        which: BudgetOverlay,
    ) -> anyhow::Result<Self> {
        let mut menu = Self::new(
            &Args {
                session: false,
                session_script: Vec::new(),
                ..args.clone()
            },
            None,
        )?;
        menu.progress_path = None;
        let catalog = Catalog::from_tags(&CampaignTags::open_with_options(
            &menu.game_dir,
            args.metaserver_plugin.as_deref(),
            &args.disabled_plugins,
        ));
        menu.session = Session::new(catalog, Progress::default());
        walk_to_level(&mut menu.session, mesh, args.difficulty)?;
        menu.session.act(Action::BriefingDone);
        menu.session.game_event(GameEvent::Loaded);
        if which == BudgetOverlay::Paused {
            menu.session.act(Action::CloseHints);
            menu.session.act(Action::OpenPause);
        }
        menu.session.take_requests();
        Ok(menu)
    }

    pub(crate) fn budget_step(&mut self, size: (u32, u32), which: BudgetOverlay) -> bool {
        let ((w, h), (x, y)) = match which {
            BudgetOverlay::Hints if size.0 >= 660 && size.1 >= 450 => ((660, 450), (575, 404)),
            BudgetOverlay::Hints => ((440, 300), (383, 269)),
            BudgetOverlay::Paused => ((302, 192), (239, 166)),
        };
        let (x, y) = (size.0 as i32 / 2 - w / 2 + x, size.1 as i32 / 2 - h / 2 + y);
        self.budget_frames += 1;
        let press = self.budget_frames.is_multiple_of(15);
        let events: Vec<UiEvent> = if !press {
            Vec::new()
        } else if self.budget_frames % 30 == 15 {
            let down = UiEvent::Button {
                left: true,
                pressed: true,
            };
            vec![UiEvent::PointerMoved { x, y }, down]
        } else {
            let up = UiEvent::Button {
                left: true,
                pressed: false,
            };
            vec![UiEvent::PointerMoved { x: 0, y: 0 }, up]
        };
        let input = FrameInput {
            now_ms: self.clock.elapsed().as_millis() as u64,
            size,
            events: &events,
            sound_busy: false,
            shift_held: false,
            ctrl_held: false,
        };
        let out = self.front_end.frame(&self.session.screen(), &input);
        debug_assert!(out.actions.is_empty(), "the press never completes");
        press
    }
}
