use std::path::{Path, PathBuf};
use std::sync::Arc;

use mandrake_common::FourCC;
use mandrake_net::game_description::{GameDescription, Plugin};
use mandrake_rec::m3::M3RecordingHeader;
use mandrake_tag::TagArchive;

use crate::action::LevelStart;
use crate::catalog::{Campaign, MaxTeams};
use crate::films::{FilmFolder, FilmGame};
use crate::net::NetMapset;
use crate::progress::Progress;
use crate::rules::PostgameChoice;
use crate::saves::SaveFolder;
use crate::screen::{Difficulty, Narration};
use crate::text::Text;
use crate::tfl::LevelCarry;

use super::recordings::has_m3_recording_of_type;
use super::{
    M3_BASE_MAPSET_NAME, M3_CAMPAIGN_END_ART, M3_CAMPAIGN_END_TEXT, M3_DEFAULT_MP_MESH,
    M3_MAX_VISITED, M3Cutscene, M3MpLevel, M3Prefs, NO_PLUGIN, coop_mapset, describe_net_game,
    films_dir, level_header, level_name, level_subtitle, m3_dir_foundation_checksum,
    m3_format_game_options, m3_game_type_name, m3_game_type_names, m3_installed_net_plugins,
    m3_mp_levels, m3_net_mapset_with_teams, m3_option_strings, m3_plugin_net_mapsets,
    m3_string_lines, m3_text, saves_dir, scan_m3_films, scan_m3_saves,
};

pub struct M3Game {
    pub game_dir: PathBuf,
    pub archive: Arc<TagArchive>,
    pub net_archive: Arc<TagArchive>,
    pub prefs: M3Prefs,
    pub our_films: Option<PathBuf>,
    pub our_saves: Option<PathBuf>,
    pub(crate) carry: Option<Box<dyn LevelCarry>>,
    pub(crate) level: Option<(FourCC, i16)>,
    pub(crate) pending_start: Option<(FourCC, i16, LevelStart)>,
    pub(crate) pending_post_cutscene: Option<M3Cutscene>,
    pub(crate) pending_after_campaign_end: Option<Box<crate::session::AfterMap>>,
    pub(crate) epilogue: Option<PostgameChoice>,
}

impl std::fmt::Debug for M3Game {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("M3Game")
            .field("game_dir", &self.game_dir)
            .field("prefs", &self.prefs)
            .field("our_films", &self.our_films)
            .field("our_saves", &self.our_saves)
            .field("carry", &self.carry)
            .field("level", &self.level)
            .finish_non_exhaustive()
    }
}

impl M3Game {
    pub fn new(
        game_dir: &Path,
        our_films: Option<PathBuf>,
        our_saves: Option<PathBuf>,
    ) -> Result<Self, String> {
        let archive = Arc::new(
            mandrake_tag::m3::open_m3_tags(game_dir)
                .map_err(|e| format!("Myth III tags in {}: {e}", game_dir.display()))?,
        );
        let net_archive = Arc::clone(&archive);
        Ok(Self::with_shared_archives(
            game_dir,
            archive,
            net_archive,
            M3Prefs::read(game_dir),
            our_films,
            our_saves,
        ))
    }

    pub fn with(
        game_dir: &Path,
        archive: TagArchive,
        prefs: M3Prefs,
        our_films: Option<PathBuf>,
        our_saves: Option<PathBuf>,
    ) -> Self {
        Self::with_shared_archive(game_dir, Arc::new(archive), prefs, our_films, our_saves)
    }

    pub fn with_shared_archive(
        game_dir: &Path,
        archive: Arc<TagArchive>,
        prefs: M3Prefs,
        our_films: Option<PathBuf>,
        our_saves: Option<PathBuf>,
    ) -> Self {
        let net_archive = mandrake_tag::m3::open_m3_tags(game_dir)
            .map(Arc::new)
            .unwrap_or_else(|_| Arc::clone(&archive));
        Self::with_shared_archives(game_dir, archive, net_archive, prefs, our_films, our_saves)
    }

    pub fn with_shared_archives(
        game_dir: &Path,
        archive: Arc<TagArchive>,
        net_archive: Arc<TagArchive>,
        prefs: M3Prefs,
        our_films: Option<PathBuf>,
        our_saves: Option<PathBuf>,
    ) -> Self {
        Self {
            game_dir: game_dir.to_path_buf(),
            archive,
            net_archive,
            prefs,
            our_films,
            our_saves,
            carry: None,
            level: None,
            pending_start: None,
            pending_post_cutscene: None,
            pending_after_campaign_end: None,
            epilogue: None,
        }
    }

    pub fn imported_progress(&self) -> Progress {
        let mut progress = Progress {
            visited: Vec::new(),
            difficulty: self.prefs.difficulty,
            ..Progress::default()
        };
        for &level in &self.prefs.visited {
            progress.mark_visited_up_to(level, NO_PLUGIN, M3_MAX_VISITED);
        }
        progress
    }

    pub fn difficulties(&self) -> Vec<Difficulty> {
        let names = m3_string_lines(&self.archive, FourCC(*b"indl"));
        let descs = m3_string_lines(&self.archive, FourCC(*b"in04"));
        names
            .into_iter()
            .enumerate()
            .filter(|(_, name)| !name.is_empty())
            .map(|(i, name)| Difficulty {
                name: Text(name),
                description: Text(descs.get(i).cloned().unwrap_or_default()),
            })
            .collect()
    }

    pub fn campaign_end(&self) -> Narration {
        let art = self
            .archive
            .find_tag_by_id(FourCC(*b"jpeg"), M3_CAMPAIGN_END_ART)
            .map(|_| M3_CAMPAIGN_END_ART);
        let text = m3_text(&self.archive, M3_CAMPAIGN_END_TEXT)
            .map(Text)
            .unwrap_or_default();
        Narration {
            art,
            text,
            narration: None,
        }
    }

    pub fn has_films(&self) -> bool {
        has_m3_recording_of_type(
            self.our_films.as_deref(),
            &films_dir(&self.game_dir),
            M3RecordingHeader::TAG_TYPE,
        )
    }

    pub fn has_saves(&self) -> bool {
        has_m3_recording_of_type(
            self.our_saves.as_deref(),
            &saves_dir(&self.game_dir),
            M3RecordingHeader::SAVE_TAG_TYPE,
        )
    }

    pub fn film_folder(&self) -> FilmFolder {
        scan_m3_films(
            self.our_films.as_deref(),
            &films_dir(&self.game_dir),
            &self.archive,
        )
    }

    pub fn save_folder(&self) -> SaveFolder {
        scan_m3_saves(
            self.our_saves.as_deref(),
            &saves_dir(&self.game_dir),
            &self.archive,
        )
    }

    pub fn is_our_film(&self, path: &Path) -> bool {
        self.our_films
            .as_deref()
            .is_some_and(|ours| crate::films::is_direct_child(ours, path))
    }

    pub fn is_our_save(&self, path: &Path) -> bool {
        self.our_saves
            .as_deref()
            .is_some_and(|ours| crate::films::is_direct_child(ours, path))
    }

    pub fn mp_levels(&self) -> Vec<M3MpLevel> {
        m3_mp_levels(&self.net_archive)
    }

    pub fn default_mp_level(&self) -> Option<M3MpLevel> {
        let levels = self.mp_levels();
        levels
            .iter()
            .find(|l| l.id == M3_DEFAULT_MP_MESH)
            .cloned()
            .or_else(|| levels.into_iter().next())
    }

    pub fn mp_level(&self, mesh: FourCC) -> Option<M3MpLevel> {
        self.mp_levels().into_iter().find(|l| l.id == mesh)
    }

    pub fn foundation_checksum(&self) -> u32 {
        m3_dir_foundation_checksum(&self.game_dir)
    }

    pub fn installed_net_plugins(&self) -> Vec<Plugin> {
        m3_installed_net_plugins(&self.game_dir)
    }

    pub fn net_mapsets(&self) -> (Vec<Campaign>, Vec<MaxTeams>) {
        let (base, mut max_teams) = m3_net_mapset_with_teams(
            &self.net_archive,
            M3_BASE_MAPSET_NAME,
            NO_PLUGIN,
            Vec::new(),
        );
        let (plugins, plugin_teams) = m3_plugin_net_mapsets(&self.game_dir);
        let mut campaigns = Vec::with_capacity(1 + plugins.len());
        campaigns.push(base);
        campaigns.extend(plugins);
        max_teams.extend(plugin_teams);
        (campaigns, max_teams)
    }

    pub fn coop_mapset(&self) -> NetMapset {
        coop_mapset(&self.net_archive, &self.prefs)
    }

    pub fn game_type_names(&self) -> Vec<Text> {
        m3_game_type_names(&self.net_archive)
    }

    pub fn game_type_name(&self, game_type: i16) -> Text {
        m3_game_type_name(&self.net_archive, game_type)
    }

    pub fn option_strings(&self) -> Vec<Text> {
        m3_option_strings(&self.net_archive)
    }

    fn open_selected_mp_plugin_archives(
        &self,
        requested: &[(String, u32)],
    ) -> (Vec<(String, TagArchive)>, bool) {
        if requested.is_empty() {
            return (Vec::new(), false);
        }
        let installed = mandrake_tag::m3::m3_installed_plugins(&self.game_dir);
        let vfs = mandrake_common::game_vfs();
        let mut opened = Vec::with_capacity(requested.len());
        let mut missing = false;
        for (name, checksum) in requested {
            let matched = installed.iter().find(|p| {
                let p_cs = u32::from_be_bytes(p.header.checksum);
                (*checksum != 0 && p_cs == *checksum) || p.matches_name(name)
            });
            match matched.and_then(|p| {
                TagArchive::open(vfs, &p.path.to_string_lossy())
                    .ok()
                    .map(|a| (p.file_name.clone(), a))
            }) {
                Some(pair) => opened.push(pair),
                None => missing = true,
            }
        }
        (opened, missing)
    }

    pub fn format_game_options(&self, description: &GameDescription) -> Vec<Text> {
        let requested: Vec<(String, u32)> = description
            .plugins
            .0
            .iter()
            .map(|p| (String::from_utf8_lossy(&p.name).into_owned(), p.checksum))
            .collect();
        let (plugin_archives, _) = self.open_selected_mp_plugin_archives(&requested);
        let mesh = FourCC(description.parameters.mesh);
        let starts = plugin_archives
            .iter()
            .rev()
            .find_map(|(_, a)| level_header(a, mesh))
            .or_else(|| level_header(&self.net_archive, mesh))
            .map_or(0, |h| h.starting_locations);
        m3_format_game_options(&self.net_archive, description, starts)
    }

    pub fn describe_net_game(&self, game: &mut FilmGame) {
        if game.plugins.is_empty() {
            describe_net_game(&self.net_archive, game);
            return;
        }
        let requested: Vec<(String, u32)> = game
            .plugins
            .iter()
            .map(|p| (p.name.clone(), p.checksum as u32))
            .collect();
        let (plugin_archives, missing) = self.open_selected_mp_plugin_archives(&requested);
        game.plugins_missing = missing;
        game.plugins_present = !missing;
        game.map_name = None;
        game.map_subtitle = None;
        game.version_of_id = i16::MAX;
        for (file_name, plugin_archive) in plugin_archives.iter().rev() {
            if let Some(header) = level_header(plugin_archive, game.mesh) {
                game.map_name = Some(Text(level_name(plugin_archive, game.mesh, &header)));
                let subtitle = level_subtitle(plugin_archive, &header);
                game.map_subtitle = (!subtitle.is_empty()).then_some(Text(subtitle));
                game.art = header.level_picture_256.or(header.pregame_art);
                game.art_plugins = vec![file_name.clone()];
                game.starting_locations = header.starting_locations;
                return;
            }
        }
        describe_net_game(&self.net_archive, game);
        game.plugins_missing = missing;
        game.plugins_present = !missing;
    }
}

impl crate::Session {
    pub fn refresh_m3_archives(
        &mut self,
        archive: Arc<TagArchive>,
        net_archive: Arc<TagArchive>,
    ) -> usize {
        if self.m3().is_none() {
            return 0;
        }
        let m3 = self.m3_mut();
        m3.archive = archive;
        m3.net_archive = net_archive;
        let game_dir = m3.game_dir.clone();
        let (net_mapsets, net_max_teams) = m3.net_mapsets();
        let catalog = crate::catalog::Catalog {
            net_mapsets,
            net_max_teams,
            difficulties: m3.difficulties(),
            campaign_end: m3.campaign_end(),
            ..crate::catalog::Catalog::default()
        };
        let installed = m3_installed_net_plugins(&game_dir);
        let count = installed.len();
        let was_new_game = matches!(self.screen(), crate::Screen::NewGame(_));
        if was_new_game {
            self.act(crate::Action::Cancel);
        }
        self.refresh_plugins(catalog, installed);
        if was_new_game {
            self.act(crate::Action::NewGame {
                all_levels: false,
                include_secret: false,
            });
        }
        self.m3_list_films();
        self.m3_list_saves();
        count
    }
}
