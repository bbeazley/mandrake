use std::path::PathBuf;

use mandrake_tag::tfl::Game;

use super::cvar::CvarValue;
use super::{ConsoleSeverity, DevConsole};

pub const BUILTIN_COMMANDS: &[(&str, &str)] = &[
    (
        "help",
        "help [cmd_or_cvar] — list commands or describe a command/cvar",
    ),
    ("list", "list [prefix] — list cvars and current values"),
    (
        "find",
        "find <substring> — search cvars by name or description",
    ),
    ("get", "get <cvar> — print cvar value, default, and bounds"),
    (
        "set",
        "set <cvar> <value> — set a cvar (or just '<cvar> <value>')",
    ),
    (
        "toggle",
        "toggle <cvar> — flip a bool or cycle an enum cvar",
    ),
    ("reset", "reset <cvar|all> — restore startup/default value"),
    ("save", "save — persist modified settings to mandrake.toml"),
    (
        "preset.dump",
        "preset.dump — print a *.preset.toml snippet for current map overrides",
    ),
    (
        "stats",
        "stats — print active game, map, tick, speed, FPS, and resolution",
    ),
    (
        "stream.stats",
        "stream.stats — print async asset streaming queue and GPU upload telemetry",
    ),
    (
        "plugins",
        "plugins — list active loaded plugins and checksums",
    ),
    (
        "plugins.reload",
        "plugins.reload — rescan plugins/ and remount plugin catalog in menus",
    ),
    (
        "plugins.registry",
        "plugins.registry [status|url <URL>|auto on|off|refresh] — view or update plugin auto-fetch settings",
    ),
    (
        "plugins.peer_uploads",
        "plugins.peer_uploads [status|on|off] — view or toggle sharing active lobby plugins with peers",
    ),
    (
        "invite.link",
        "invite.link <host[:port]> <room> — print shareable HTTPS and mandrake:// invite links",
    ),
    (
        "invite.join",
        "invite.join <mandrake://...> — validate an invite URL and join in menus (or show join target)",
    ),
    (
        "sync_status",
        "sync_status — print deterministic sync health",
    ),
    ("clear", "clear — clear console output log"),
];

#[derive(Clone, Debug, Default)]
pub struct ConsoleStats {
    pub game: &'static str,
    pub map_id: String,
    pub map_name: String,
    pub tick: u32,
    pub game_speed: String,
    pub fps: f32,
    pub frame_ms: f32,
    pub resolution: (u32, u32),
    pub scene_resolution: (u32, u32),
    pub frame_budget_enabled: bool,
    pub frame_budget_detail: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginInfo {
    pub name: String,
    pub checksum: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncHealth {
    Ok { tick: u32 },
    OutOfSync { tick: u32 },
    NotApplicable,
}

#[derive(Clone, Debug)]
pub struct PresetDumpData {
    pub game: Game,
    pub mesh_id: String,
    pub lighting: Option<crate::lighting::MapLighting>,
    pub fog: Option<crate::fog_config::FogSettings>,
    pub fog_enabled: bool,
    pub water_enhanced: bool,
    pub water: Option<mandrake_view::water::WaterSettings>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConsoleStreamStats {
    pub enabled: bool,
    pub budget_mb: f32,
    pub stats: mandrake_render::upload_budget::StreamingStats,
}

impl Default for ConsoleStreamStats {
    fn default() -> Self {
        Self {
            enabled: true,
            budget_mb: crate::args::DEFAULT_STREAM_BUDGET_MB,
            stats: mandrake_render::upload_budget::StreamingStats::default(),
        }
    }
}

pub trait DevConsoleHost {
    fn apply_cvar(&mut self, name: &str, value: &CvarValue) -> Result<Option<String>, String>;
    fn stats(&self) -> ConsoleStats;
    fn stream_stats(&self) -> ConsoleStreamStats {
        ConsoleStreamStats::default()
    }
    fn plugins(&self) -> Vec<PluginInfo>;
    fn sync_status(&self) -> SyncHealth;
    fn preset_dump_data(&self) -> PresetDumpData;
    fn save_path(&self) -> Option<PathBuf>;

    fn on_preset_dumped(&mut self, snippet: &str) {
        #[cfg(not(target_arch = "wasm32"))]
        println!("{snippet}");
        #[cfg(target_arch = "wasm32")]
        let _ = snippet;
    }

    fn reload_plugins(&mut self) -> Result<String, String> {
        Err("plugins.reload is not supported in this view".to_owned())
    }

    fn plugin_registry_command(&mut self, _args: &[String]) -> Result<String, String> {
        Err("plugins.registry is not supported in this view".to_owned())
    }

    fn plugin_peer_uploads_command(&mut self, _args: &[String]) -> Result<String, String> {
        Err("plugins.peer_uploads is not supported in this view".to_owned())
    }

    fn invite_join(&mut self, target: &mandrake_conf::InviteTarget) -> Result<String, String> {
        Ok(format!(
            "validated invite target ({}); run 'mandrake --open-url {}' or join from the main menu",
            target.display_summary(),
            target.to_mandrake_url(),
        ))
    }
}

pub fn tokenize(line: &str) -> Result<Vec<String>, String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    let mut chars = line.chars().peekable();

    while let Some(ch) = chars.next() {
        match quote {
            Some(q) => {
                if ch == '\\' && q == '"' {
                    match chars.next() {
                        Some('n') => current.push('\n'),
                        Some('t') => current.push('\t'),
                        Some(escaped) => current.push(escaped),
                        None => return Err("unterminated escape sequence".to_owned()),
                    }
                } else if ch == q {
                    quote = None;
                } else {
                    current.push(ch);
                }
            }
            None => match ch {
                '"' | '\'' => {
                    quote = Some(ch);
                    in_token = true;
                }
                c if c.is_whitespace() => {
                    if in_token {
                        tokens.push(std::mem::take(&mut current));
                        in_token = false;
                    }
                }
                '\\' => {
                    in_token = true;
                    match chars.next() {
                        Some(escaped) => current.push(escaped),
                        None => current.push('\\'),
                    }
                }
                other => {
                    in_token = true;
                    current.push(other);
                }
            },
        }
    }

    if let Some(q) = quote {
        return Err(format!("unterminated quote ({q})"));
    }
    if in_token {
        tokens.push(current);
    }
    Ok(tokens)
}

pub fn execute_line(console: &mut DevConsole, line: &str, host: &mut dyn DevConsoleHost) {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return;
    }

    let tokens = match tokenize(trimmed) {
        Ok(t) => t,
        Err(e) => {
            console.log(ConsoleSeverity::Error, format!("parse error: {e}"));
            return;
        }
    };
    if tokens.is_empty() {
        return;
    }

    let cmd = tokens[0].to_ascii_lowercase();
    let args = &tokens[1..];

    match cmd.as_str() {
        "help" => cmd_help(console, args),
        "list" => cmd_list(console, args),
        "find" => cmd_find(console, args),
        "get" => cmd_get(console, args),
        "set" => cmd_set(console, args, host),
        "toggle" => cmd_toggle(console, args, host),
        "reset" => cmd_reset(console, args, host),
        "save" => cmd_save(console, host),
        "preset.dump" => cmd_preset_dump(console, host),
        "stats" => cmd_stats(console, host),
        "stream.stats" => cmd_stream_stats(console, host),
        "plugins" => cmd_plugins(console, host),
        "plugins.reload" => cmd_plugins_reload(console, host),
        "plugins.registry" => cmd_plugins_registry(console, args, host),
        "plugins.peer_uploads" => cmd_plugins_peer_uploads(console, args, host),
        "invite.link" => cmd_invite_link(console, args),
        "invite.join" => cmd_invite_join(console, args, host),
        "sync_status" => cmd_sync_status(console, host),
        "clear" => console.clear_output(),
        other => {
            if console.registry.get(other).is_some() {
                if args.is_empty() {
                    print_cvar_detail(console, other);
                } else {
                    let joined = args.join(" ");
                    apply_cvar_str(console, other, &joined, host);
                }
            } else {
                console.log(
                    ConsoleSeverity::Error,
                    format!("unknown command or cvar '{other}'. Type 'help' or 'list'."),
                );
            }
        }
    }
}

fn cmd_help(console: &mut DevConsole, args: &[String]) {
    if let Some(target) = args.first() {
        let lower = target.to_ascii_lowercase();
        if let Some((_, desc)) = BUILTIN_COMMANDS.iter().find(|(name, _)| *name == lower) {
            console.log(ConsoleSeverity::Info, (*desc).to_owned());
            return;
        }
        if console.registry.get(&lower).is_some() {
            print_cvar_detail(console, &lower);
            return;
        }
        console.log(
            ConsoleSeverity::Warn,
            format!("no command or cvar named '{target}'"),
        );
        return;
    }

    console.log(ConsoleSeverity::Success, "Commands:".to_owned());
    for (_, desc) in BUILTIN_COMMANDS {
        console.log(ConsoleSeverity::Info, format!("  {desc}"));
    }
    console.log(
        ConsoleSeverity::Info,
        "Tip: '<cvar>' prints its value, '<cvar> <val>' sets it, Tab autocompletes.".to_owned(),
    );
}

fn cmd_list(console: &mut DevConsole, args: &[String]) {
    let prefix = args.first().map_or("", String::as_str);
    let lines: Vec<String> = console
        .registry
        .matching_prefix(prefix)
        .into_iter()
        .map(|entry| {
            let mark = if entry.modified { "*" } else { " " };
            format!("{mark} {:<28} = {}", entry.meta.name, entry.value)
        })
        .collect();
    if lines.is_empty() {
        console.log(
            ConsoleSeverity::Warn,
            format!("no cvars matching prefix '{prefix}'"),
        );
        return;
    }
    for line in lines {
        console.log(ConsoleSeverity::Info, line);
    }
}

fn cmd_find(console: &mut DevConsole, args: &[String]) {
    let Some(needle) = args.first() else {
        console.log(ConsoleSeverity::Warn, "usage: find <substring>".to_owned());
        return;
    };
    let lines: Vec<String> = console
        .registry
        .find(needle)
        .into_iter()
        .map(|entry| {
            format!(
                "  {:<28} = {:<10}  {}",
                entry.meta.name, entry.value, entry.meta.description
            )
        })
        .collect();
    if lines.is_empty() {
        console.log(
            ConsoleSeverity::Warn,
            format!("no cvars matching '{needle}'"),
        );
        return;
    }
    for line in lines {
        console.log(ConsoleSeverity::Info, line);
    }
}

fn cmd_get(console: &mut DevConsole, args: &[String]) {
    let Some(name) = args.first() else {
        console.log(ConsoleSeverity::Warn, "usage: get <cvar>".to_owned());
        return;
    };
    let lower = name.to_ascii_lowercase();
    print_cvar_detail(console, &lower);
}

fn print_cvar_detail(console: &mut DevConsole, name: &str) {
    let Some(entry) = console.registry.get(name) else {
        console.log(ConsoleSeverity::Error, format!("unknown cvar '{name}'"));
        return;
    };
    let bounds = entry.meta.bounds.describe();
    let bounds_part = if bounds.is_empty() {
        String::new()
    } else {
        format!(", range: {bounds}")
    };
    let line = format!(
        "{} = {} (default: {}{bounds_part})",
        entry.meta.name, entry.value, entry.meta.default
    );
    let desc = format!("  {}", entry.meta.description);
    console.log(ConsoleSeverity::Info, line);
    console.log(ConsoleSeverity::Info, desc);
}

fn cmd_set(console: &mut DevConsole, args: &[String], host: &mut dyn DevConsoleHost) {
    if args.len() < 2 {
        console.log(
            ConsoleSeverity::Warn,
            "usage: set <cvar> <value>".to_owned(),
        );
        return;
    }
    let name = args[0].to_ascii_lowercase();
    let raw = args[1..].join(" ");
    apply_cvar_str(console, &name, &raw, host);
}

fn apply_cvar_str(console: &mut DevConsole, name: &str, raw: &str, host: &mut dyn DevConsoleHost) {
    let prev = console
        .registry
        .get(name)
        .map(|e| (e.value.clone(), e.modified));
    let parsed = match console.registry.set_from_str(name, raw) {
        Ok(v) => v,
        Err(e) => {
            console.log(ConsoleSeverity::Error, e);
            return;
        }
    };
    match host.apply_cvar(name, &parsed) {
        Ok(note) => {
            let final_val = console
                .registry
                .value(name)
                .cloned()
                .unwrap_or_else(|| parsed.clone());
            let suffix = match note {
                Some(n) if !n.is_empty() => format!(" [{n}]"),
                _ => String::new(),
            };
            console.log(
                ConsoleSeverity::Success,
                format!("{name} = {final_val}{suffix}"),
            );
        }
        Err(e) => {
            if let Some((old_val, old_mod)) = prev {
                let _ = console.registry.set_value(name, old_val);
                if !old_mod {
                    let _ = console.registry.reset(name);
                }
            }
            console.log(ConsoleSeverity::Error, format!("{name}: {e}"));
        }
    }
}

fn cmd_toggle(console: &mut DevConsole, args: &[String], host: &mut dyn DevConsoleHost) {
    let Some(name) = args.first() else {
        console.log(ConsoleSeverity::Warn, "usage: toggle <cvar>".to_owned());
        return;
    };
    let lower = name.to_ascii_lowercase();
    let prev = console
        .registry
        .get(&lower)
        .map(|e| (e.value.clone(), e.modified));
    let next = match console.registry.toggle(&lower) {
        Ok(v) => v,
        Err(e) => {
            console.log(ConsoleSeverity::Error, e);
            return;
        }
    };
    match host.apply_cvar(&lower, &next) {
        Ok(note) => {
            let final_val = console
                .registry
                .value(&lower)
                .cloned()
                .unwrap_or_else(|| next.clone());
            let suffix = match note {
                Some(n) if !n.is_empty() => format!(" [{n}]"),
                _ => String::new(),
            };
            console.log(
                ConsoleSeverity::Success,
                format!("{lower} = {final_val}{suffix}"),
            );
        }
        Err(e) => {
            if let Some((old_val, old_mod)) = prev {
                let _ = console.registry.set_value(&lower, old_val);
                if !old_mod {
                    let _ = console.registry.reset(&lower);
                }
            }
            console.log(ConsoleSeverity::Error, format!("{lower}: {e}"));
        }
    }
}

fn cmd_reset(console: &mut DevConsole, args: &[String], host: &mut dyn DevConsoleHost) {
    let Some(target) = args.first() else {
        console.log(ConsoleSeverity::Warn, "usage: reset <cvar|all>".to_owned());
        return;
    };
    let lower = target.to_ascii_lowercase();
    if lower == "all" {
        let changed = console.registry.reset_all();
        if changed.is_empty() {
            console.log(
                ConsoleSeverity::Info,
                "all cvars are already at their defaults".to_owned(),
            );
            return;
        }
        for (name, val) in changed {
            match host.apply_cvar(name, &val) {
                Ok(note) => {
                    let suffix = match note {
                        Some(n) if !n.is_empty() => format!(" [{n}]"),
                        _ => String::new(),
                    };
                    console.log(ConsoleSeverity::Success, format!("{name} = {val}{suffix}"));
                }
                Err(e) => {
                    console.log(ConsoleSeverity::Error, format!("{name}: {e}"));
                }
            }
        }
        return;
    }
    match console.registry.reset(&lower) {
        Ok(val) => match host.apply_cvar(&lower, &val) {
            Ok(note) => {
                let suffix = match note {
                    Some(n) if !n.is_empty() => format!(" [{n}]"),
                    _ => String::new(),
                };
                console.log(
                    ConsoleSeverity::Success,
                    format!("{lower} = {val} (reset){suffix}"),
                );
            }
            Err(e) => console.log(ConsoleSeverity::Error, format!("{lower}: {e}")),
        },
        Err(e) => console.log(ConsoleSeverity::Error, e),
    }
}

fn cmd_save(console: &mut DevConsole, host: &mut dyn DevConsoleHost) {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = host;
        console.log(
            ConsoleSeverity::Warn,
            "save is unavailable in the browser build (no local config file)".to_owned(),
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        let Some(path) = host.save_path() else {
            console.log(
                ConsoleSeverity::Warn,
                "no active settings file path to save to".to_owned(),
            );
            return;
        };
        let mut saved_keys = Vec::new();
        let res = crate::conf::patch_file(&path, |text| {
            let (patched, keys) = console.registry.patch_toml_text(text)?;
            saved_keys = keys;
            Ok(patched)
        });
        match res {
            Ok(()) => {
                if saved_keys.is_empty() {
                    console.log(
                        ConsoleSeverity::Info,
                        "no modified config-backed cvars to save".to_owned(),
                    );
                } else {
                    console.registry.clear_modified_saved();
                    console.log(
                        ConsoleSeverity::Success,
                        format!(
                            "saved {} setting(s) to {}:",
                            saved_keys.len(),
                            path.display()
                        ),
                    );
                    for key in saved_keys {
                        console.log(ConsoleSeverity::Info, format!("  {key}"));
                    }
                }
            }
            Err(e) => {
                console.log(
                    ConsoleSeverity::Error,
                    format!("failed to save {}: {e}", path.display()),
                );
            }
        }
    }
}

fn cmd_preset_dump(console: &mut DevConsole, host: &mut dyn DevConsoleHost) {
    let data = host.preset_dump_data();
    let snippet = format_preset_dump(&data);
    host.on_preset_dumped(&snippet);
    console.log(
        ConsoleSeverity::Success,
        format!(
            "preset snippet for {} (also printed to stdout):",
            data.mesh_id
        ),
    );
    for line in snippet.lines() {
        console.log(ConsoleSeverity::Info, line.to_owned());
    }
}

fn cmd_stats(console: &mut DevConsole, host: &mut dyn DevConsoleHost) {
    let s = host.stats();
    console.log(
        ConsoleSeverity::Success,
        format!(
            "{} | map: {} ({}) | tick: {} | speed: {}",
            s.game, s.map_id, s.map_name, s.tick, s.game_speed
        ),
    );
    let fps_str = if s.fps > 0.0 {
        format!("{:.1} fps ({:.2} ms)", s.fps, s.frame_ms)
    } else if s.frame_ms > 0.0 {
        format!("{:.2} ms", s.frame_ms)
    } else {
        "-- fps".to_owned()
    };
    console.log(
        ConsoleSeverity::Info,
        format!(
            "  render: {}x{} (scene {}x{}) | {fps_str}",
            s.resolution.0, s.resolution.1, s.scene_resolution.0, s.scene_resolution.1
        ),
    );
    let frame_budget_enabled = s.frame_budget_enabled
        || console
            .registry
            .value("display.frame_budget")
            .and_then(CvarValue::as_bool)
            .unwrap_or(false);
    if let Some(detail) = s.frame_budget_detail {
        console.log(ConsoleSeverity::Info, format!("  frame budget: {detail}"));
    } else if frame_budget_enabled {
        console.log(
            ConsoleSeverity::Info,
            format!(
                "  frame budget: active (target 4.00 ms / 240 fps; current {:.2} ms)",
                s.frame_ms
            ),
        );
    }
    let st = host.stream_stats();
    console.log(
        ConsoleSeverity::Info,
        format!(
            "  {}",
            crate::asset_stream::AssetStreamer::format_stats_line(
                &st.stats,
                st.enabled,
                st.budget_mb,
            )
        ),
    );
}

fn cmd_stream_stats(console: &mut DevConsole, host: &mut dyn DevConsoleHost) {
    let st = host.stream_stats();
    console.log(
        ConsoleSeverity::Success,
        crate::asset_stream::AssetStreamer::format_stats_line(&st.stats, st.enabled, st.budget_mb),
    );
}

fn cmd_plugins(console: &mut DevConsole, host: &mut dyn DevConsoleHost) {
    let plugins = host.plugins();
    if plugins.is_empty() {
        console.log(ConsoleSeverity::Info, "no active plugins loaded".to_owned());
        return;
    }
    console.log(
        ConsoleSeverity::Success,
        format!("active plugins ({}):", plugins.len()),
    );
    for p in plugins {
        console.log(
            ConsoleSeverity::Info,
            format!("  {}  (checksum: 0x{:08x})", p.name, p.checksum),
        );
    }
}

fn cmd_plugins_reload(console: &mut DevConsole, host: &mut dyn DevConsoleHost) {
    match host.reload_plugins() {
        Ok(msg) => console.log(ConsoleSeverity::Success, msg),
        Err(err) => console.log(ConsoleSeverity::Error, err),
    }
}

fn cmd_plugins_registry(console: &mut DevConsole, args: &[String], host: &mut dyn DevConsoleHost) {
    match host.plugin_registry_command(args) {
        Ok(msg) => console.log(ConsoleSeverity::Info, msg),
        Err(err) => console.log(ConsoleSeverity::Error, err),
    }
}

fn cmd_plugins_peer_uploads(
    console: &mut DevConsole,
    args: &[String],
    host: &mut dyn DevConsoleHost,
) {
    match host.plugin_peer_uploads_command(args) {
        Ok(msg) => console.log(ConsoleSeverity::Info, msg),
        Err(err) => console.log(ConsoleSeverity::Error, err),
    }
}

fn cmd_invite_link(console: &mut DevConsole, args: &[String]) {
    if args.len() != 2 {
        console.log(
            ConsoleSeverity::Warn,
            "usage: invite.link <host[:port]> <room>".to_owned(),
        );
        return;
    }
    match crate::invite::format_console_invite_links(&args[0], &args[1]) {
        Ok(msg) => {
            for line in msg.lines() {
                console.log(ConsoleSeverity::Success, line.to_owned());
            }
        }
        Err(err) => console.log(ConsoleSeverity::Error, err),
    }
}

fn cmd_invite_join(console: &mut DevConsole, args: &[String], host: &mut dyn DevConsoleHost) {
    let Some(raw) = args.first().filter(|_| args.len() == 1) else {
        console.log(
            ConsoleSeverity::Warn,
            "usage: invite.join <mandrake://...>".to_owned(),
        );
        return;
    };
    let target = match mandrake_conf::InviteTarget::parse(raw.trim()) {
        Ok(t) => t,
        Err(err) => {
            console.log(ConsoleSeverity::Error, format!("invalid invite URL: {err}"));
            return;
        }
    };
    match host.invite_join(&target) {
        Ok(msg) => console.log(ConsoleSeverity::Success, msg),
        Err(err) => console.log(ConsoleSeverity::Error, err),
    }
}

fn cmd_sync_status(console: &mut DevConsole, host: &mut dyn DevConsoleHost) {
    match host.sync_status() {
        SyncHealth::Ok { tick } => {
            console.log(
                ConsoleSeverity::Success,
                format!("sync_status: OK (tick {tick})"),
            );
        }
        SyncHealth::OutOfSync { tick } => {
            console.log(
                ConsoleSeverity::Error,
                format!("sync_status: OUT OF SYNC at tick {tick}"),
            );
        }
        SyncHealth::NotApplicable => {
            console.log(
                ConsoleSeverity::Info,
                "sync_status: OK (no active sync check)".to_owned(),
            );
        }
    }
}

pub fn format_preset_dump(data: &PresetDumpData) -> String {
    let mut out = String::new();
    let mesh_id = &data.mesh_id;
    let (lighting_table, fog_table, water_table) = match data.game {
        Game::Tfl => (
            format!("lighting.tfl.map.{mesh_id}"),
            format!("fog.tfl.map.{mesh_id}"),
            format!("water.tfl.map.{mesh_id}"),
        ),
        Game::Myth2 | Game::Myth3 => (
            format!("lighting.map.{mesh_id}"),
            format!("fog.map.{mesh_id}"),
            format!("water.map.{mesh_id}"),
        ),
    };

    out.push_str("schema_version = 1\n");

    if let Some(lighting) = data.lighting {
        out.push('\n');
        out.push_str(&format!("[{lighting_table}]\n"));
        if lighting.enabled {
            let tint = lighting.base_ambient_tint;
            let peak = tint[0].max(tint[1]).max(tint[2]);
            let (darkness, ambient) = if peak > 1e-4 {
                (
                    peak.clamp(0.0, 1.0),
                    [tint[0] / peak, tint[1] / peak, tint[2] / peak],
                )
            } else {
                (0.0, [1.0, 1.0, 1.0])
            };
            out.push_str(&format!("darkness = {darkness:.3}\n"));
            out.push_str(&format!(
                "ambient_color = [{:.3}, {:.3}, {:.3}]\n",
                ambient[0], ambient[1], ambient[2]
            ));
            out.push_str(&format!(
                "light_intensity = {:.3}\n",
                lighting.light_intensity
            ));
        }
        if let Some(sun) = lighting.sun {
            out.push_str(&format!("sun_elevation = {:.2}\n", sun.elevation));
            out.push_str(&format!("sun_azimuth = {:.2}\n", sun.azimuth));
            out.push_str(&format!(
                "sun_color = [{:.3}, {:.3}, {:.3}]\n",
                sun.color[0], sun.color[1], sun.color[2]
            ));
            out.push_str(&format!("sun_intensity = {:.3}\n", sun.intensity));
            out.push_str(&format!(
                "sun_shadow_strength = {:.3}\n",
                sun.shadow_strength
            ));
        }
    }

    if data.fog_enabled
        && let Some(fog) = data.fog
    {
        out.push('\n');
        out.push_str(&format!("[{fog_table}]\n"));
        out.push_str(&format!("opacity = {:.3}\n", fog.opacity));
        out.push_str(&format!("falloff = {:.3}\n", fog.falloff));
        out.push_str(&format!("base = {:.3}\n", fog.base));
        if let Some(color) = fog.color {
            out.push_str(&format!(
                "color = [{:.3}, {:.3}, {:.3}]\n",
                color[0], color[1], color[2]
            ));
        }
        out.push_str(&format!("patchiness = {:.3}\n", fog.patchiness));
        out.push_str(&format!("patch_size = {:.3}\n", fog.patch_size));
        out.push_str(&format!("speed = {:.3}\n", fog.speed));
        out.push_str(&format!("coverage = {:.3}\n", fog.coverage));
        out.push_str(&format!("softness = {:.3}\n", fog.softness));
    }

    if data.water_enhanced
        && let Some(water) = data.water
    {
        out.push('\n');
        out.push_str(&format!("[{water_table}]\n"));
        out.push_str(&format!("turbidity = {:.3}\n", water.turbidity));
        out.push_str(&format!(
            "reflection_strength = {:.3}\n",
            water.reflection_strength
        ));
        out.push_str(&format!("specular = {:.3}\n", water.specular));
        out.push_str(&format!("shore_swash = {:.3}\n", water.shore_swash));
    }

    out
}

pub fn complete_input(console: &mut DevConsole) {
    let cursor = console.cursor.min(console.input.len());
    let before = &console.input[..cursor];
    let after = &console.input[cursor..];

    let trailing_space = before.ends_with(char::is_whitespace);
    let parts: Vec<&str> = before.split_whitespace().collect();

    let (token_start, candidates): (usize, Vec<String>) = if parts.is_empty() {
        let mut all: Vec<String> = BUILTIN_COMMANDS
            .iter()
            .map(|(name, _)| (*name).to_owned())
            .collect();
        all.extend(console.registry.names().map(str::to_owned));
        all.sort();
        (cursor, all)
    } else if parts.len() == 1 && !trailing_space {
        let prefix = parts[0].to_ascii_lowercase();
        let start = before.len() - parts[0].len();
        let mut matches: Vec<String> = BUILTIN_COMMANDS
            .iter()
            .map(|(name, _)| *name)
            .filter(|name| name.starts_with(&prefix))
            .map(str::to_owned)
            .collect();
        matches.extend(
            console
                .registry
                .names()
                .filter(|name| name.to_ascii_lowercase().starts_with(&prefix))
                .map(str::to_owned),
        );
        matches.sort();
        matches.dedup();
        (start, matches)
    } else {
        let first = parts[0].to_ascii_lowercase();
        let (arg_index, current_word, word_start) = if trailing_space {
            (parts.len(), "", cursor)
        } else {
            let w = *parts.last().unwrap_or(&"");
            (parts.len() - 1, w, before.len() - w.len())
        };
        let lower_word = current_word.to_ascii_lowercase();

        let matches: Vec<String> = match (first.as_str(), arg_index) {
            ("help", 1) => {
                let mut m: Vec<String> = BUILTIN_COMMANDS
                    .iter()
                    .map(|(n, _)| *n)
                    .filter(|n| n.starts_with(&lower_word))
                    .map(str::to_owned)
                    .collect();
                m.extend(
                    console
                        .registry
                        .names()
                        .filter(|n| n.to_ascii_lowercase().starts_with(&lower_word))
                        .map(str::to_owned),
                );
                m.sort();
                m.dedup();
                m
            }
            ("get" | "set" | "toggle" | "list", 1) => console
                .registry
                .names()
                .filter(|n| n.to_ascii_lowercase().starts_with(&lower_word))
                .map(str::to_owned)
                .collect(),
            ("reset", 1) => {
                let mut m: Vec<String> = console
                    .registry
                    .names()
                    .filter(|n| n.to_ascii_lowercase().starts_with(&lower_word))
                    .map(str::to_owned)
                    .collect();
                if "all".starts_with(&lower_word) {
                    m.push("all".to_owned());
                    m.sort();
                }
                m
            }
            ("plugins.registry", 1) => ["auto", "refresh", "status", "url"]
                .into_iter()
                .filter(|sub| sub.starts_with(&lower_word))
                .map(str::to_owned)
                .collect(),
            ("plugins.peer_uploads", 1) => ["off", "on", "status"]
                .into_iter()
                .filter(|sub| sub.starts_with(&lower_word))
                .map(str::to_owned)
                .collect(),
            ("plugins.registry", 2)
                if parts.get(1).is_some_and(|p| p.eq_ignore_ascii_case("auto")) =>
            {
                ["off", "on"]
                    .into_iter()
                    .filter(|v| v.starts_with(&lower_word))
                    .map(str::to_owned)
                    .collect()
            }
            ("set", 2) => {
                let cvar_name = parts.get(1).map(|s| s.to_ascii_lowercase());
                cvar_name
                    .and_then(|n| console.registry.value(&n))
                    .and_then(CvarValue::choices)
                    .map(|choices| {
                        choices
                            .iter()
                            .filter(|c| c.to_ascii_lowercase().starts_with(&lower_word))
                            .map(|c| (*c).to_owned())
                            .collect()
                    })
                    .unwrap_or_default()
            }
            (cvar_name, 1) => console
                .registry
                .value(cvar_name)
                .and_then(CvarValue::choices)
                .map(|choices| {
                    choices
                        .iter()
                        .filter(|c| c.to_ascii_lowercase().starts_with(&lower_word))
                        .map(|c| (*c).to_owned())
                        .collect()
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        (word_start, matches)
    };

    if candidates.is_empty() {
        return;
    }

    if candidates.len() == 1 {
        let mut replacement = candidates[0].clone();
        if after.is_empty() || !after.starts_with(char::is_whitespace) {
            replacement.push(' ');
        }
        let new_input = format!("{}{}{}", &console.input[..token_start], replacement, after);
        console.cursor = token_start + replacement.len();
        console.input = new_input;
        console.bump_revision();
        return;
    }

    let prefix = longest_common_prefix(&candidates);
    let current_slice = &console.input[token_start..cursor];
    if prefix.len() > current_slice.len() {
        let new_input = format!("{}{}{}", &console.input[..token_start], prefix, after);
        console.cursor = token_start + prefix.len();
        console.input = new_input;
        console.bump_revision();
    }

    console.log(ConsoleSeverity::Info, candidates.join("  "));
}

fn longest_common_prefix(items: &[String]) -> String {
    let Some(first) = items.first() else {
        return String::new();
    };
    let mut prefix = first.as_str();
    for item in &items[1..] {
        let common = prefix
            .char_indices()
            .zip(item.chars())
            .take_while(|((_, a), b)| a.eq_ignore_ascii_case(b))
            .last()
            .map_or(0, |((idx, ch), _)| idx + ch.len_utf8());
        prefix = &prefix[..common];
        if prefix.is_empty() {
            break;
        }
    }
    prefix.to_owned()
}
