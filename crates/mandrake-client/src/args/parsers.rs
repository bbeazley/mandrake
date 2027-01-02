use super::types::{ForceEnd, MAX_STREAM_BUDGET_MB, MIN_STREAM_BUDGET_MB, ScriptStep};

pub(super) fn parse_force_end(text: &str) -> Result<ForceEnd, String> {
    let (kind, tick) = text
        .split_once('@')
        .ok_or_else(|| "win@TICK or loss@TICK".to_owned())?;
    let win = match kind {
        "win" => true,
        "loss" => false,
        _ => return Err(format!("{kind}: win or loss")),
    };
    let tick = tick.parse().map_err(|e| format!("{tick}: {e}"))?;
    Ok(ForceEnd { win, tick })
}

pub(super) fn parse_menu_art(text: &str) -> Result<crate::interface_config::MenuArt, String> {
    crate::interface_config::MenuArt::parse(text)
        .ok_or_else(|| "expected \"800x600\", \"stock\", or an interface plugin name".to_owned())
}

pub(super) fn parse_addon_choice(text: &str) -> Result<mandrake_conf::AddonChoice, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("expected \"auto\", \"stock\", or a type-6 add-on plugin name".to_owned());
    }
    Ok(mandrake_conf::AddonChoice::from_toml_str(trimmed))
}

pub(super) fn parse_non_empty_name(text: &str) -> Result<String, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("expected a non-empty plugin name".to_owned());
    }
    Ok(trimmed.to_owned())
}

pub(super) fn parse_metaserver_room(text: &str) -> Result<i16, String> {
    let room: i16 = text.trim().parse().map_err(|_| {
        format!(
            "invalid metaserver room id '{text}': expected 0..={}",
            i16::MAX
        )
    })?;
    if room < 0 {
        return Err(format!("metaserver room id must be >= 0 (got {room})"));
    }
    Ok(room)
}

pub(super) fn parse_metaserver_join_host(text: &str) -> Result<u32, String> {
    let id: u32 = text.trim().parse().map_err(|_| {
        format!("invalid metaserver host user id '{text}': expected positive integer")
    })?;
    if id == 0 {
        return Err("metaserver host user id must be > 0".to_owned());
    }
    Ok(id)
}

pub(super) fn parse_metaserver_game_name(text: &str) -> Result<String, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("expected a non-empty game name".to_owned());
    }
    Ok(trimmed.to_owned())
}

pub(super) fn parse_room_code(text: &str) -> Result<String, String> {
    mandrake_conf::validate_room_code(text.trim()).map_err(|e| e.to_string())
}

pub(super) fn parse_open_url(text: &str) -> Result<String, String> {
    let trimmed = text.trim();
    mandrake_conf::InviteTarget::parse(trimmed).map_err(|e| e.to_string())?;
    Ok(trimmed.to_owned())
}

pub(super) fn parse_join_lobby(text: &str) -> Result<String, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("expected a HOST:PORT address".to_owned());
    }
    Ok(trimmed.to_owned())
}

pub(crate) fn parse_spectate_address(text: &str) -> Result<String, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("expected a HOST[:PORT] spectator address".to_owned());
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err("spectator address must not contain whitespace".to_owned());
    }
    let default_port = mandrake_net::spectator::DEFAULT_SPECTATOR_PORT;
    if let Some(rest) = trimmed.strip_prefix('[') {
        let (host, after) = rest
            .split_once(']')
            .ok_or_else(|| "unterminated IPv6 bracket in spectator address".to_owned())?;
        if host.is_empty() {
            return Err("empty host in spectator address".to_owned());
        }
        if after.is_empty() {
            return Ok(format!("[{host}]:{default_port}"));
        }
        let port_str = after
            .strip_prefix(':')
            .ok_or_else(|| format!("unexpected suffix '{after}' after IPv6 host"))?;
        let port: u16 = port_str
            .parse()
            .map_err(|_| format!("invalid spectator port '{port_str}'"))?;
        if port == 0 {
            return Err("spectator port must be > 0".to_owned());
        }
        return Ok(format!("[{host}]:{port}"));
    }
    if let Some((host, port_str)) = trimmed.rsplit_once(':') {
        if host.contains(':') {
            return Err("IPv6 addresses must be enclosed in brackets, e.g. [::1]:3454".to_owned());
        }
        if host.is_empty() {
            return Err("empty host in spectator address".to_owned());
        }
        let port: u16 = port_str
            .parse()
            .map_err(|_| format!("invalid spectator port '{port_str}'"))?;
        if port == 0 {
            return Err("spectator port must be > 0".to_owned());
        }
        return Ok(format!("{host}:{port}"));
    }
    Ok(format!("{trimmed}:{default_port}"))
}

pub(super) fn parse_stream_budget_mb(text: &str) -> Result<f32, String> {
    let value: f32 = text.trim().parse().map_err(|_| {
        format!(
            "{text}: expected a number in MiB ({MIN_STREAM_BUDGET_MB}..={MAX_STREAM_BUDGET_MB})"
        )
    })?;
    if !value.is_finite() || !(MIN_STREAM_BUDGET_MB..=MAX_STREAM_BUDGET_MB).contains(&value) {
        return Err(format!(
            "stream budget must be between {MIN_STREAM_BUDGET_MB} and {MAX_STREAM_BUDGET_MB} MiB"
        ));
    }
    Ok(value)
}

pub(super) fn parse_water_shore_waves(text: &str) -> Result<f32, String> {
    let value: f32 = text
        .trim()
        .parse()
        .map_err(|_| format!("{text}: expected a number from 0 to 1"))?;
    if !value.is_finite() || !(0.0..=1.0).contains(&value) {
        return Err("shore waves factor must be between 0 and 1".to_owned());
    }
    Ok(value)
}

pub(super) fn parse_positive_finite_f32(text: &str) -> Result<f32, String> {
    let value: f32 = text
        .trim()
        .parse()
        .map_err(|_| format!("invalid duration `{text}`: expected a positive finite number"))?;
    if !value.is_finite() || value <= 0.0 {
        return Err(format!(
            "duration `{text}` must be a finite number greater than 0"
        ));
    }
    Ok(value)
}

pub(super) fn parse_script_step(text: &str) -> Result<ScriptStep, String> {
    let (word, tick) = match text.split_once('@') {
        Some((word, tick)) => (
            word,
            Some(tick.parse().map_err(|e| format!("{tick}: {e}"))?),
        ),
        None => (text, None),
    };
    Ok(match (word, tick) {
        ("tutorial", None) => ScriptStep::Tutorial,
        ("quit", None) => ScriptStep::Quit,
        ("intro", None) => ScriptStep::Intro,
        ("restart", None) => ScriptStep::Restart,
        ("next", None) => ScriptStep::Next,
        ("skip", None) => ScriptStep::Skip,
        ("menu", None) => ScriptStep::Menu,
        ("fail-next-load", None) => ScriptStep::FailNextLoad,
        ("pause", Some(tick)) => ScriptStep::Pause(tick),
        ("pause-restart", Some(tick)) => ScriptStep::PauseRestart(tick),
        ("pause-quit", Some(tick)) => ScriptStep::PauseQuit(tick),
        ("pause-resume", Some(tick)) => ScriptStep::PauseResume(tick),
        _ => return Err(format!("{text}: no such step")),
    })
}

pub(crate) fn parse_resolution_scale(text: &str) -> Result<f32, String> {
    let trimmed = text.trim();
    if trimmed.eq_ignore_ascii_case("native") {
        return Ok(1.0);
    }
    let err = || {
        format!(
            "invalid resolution scale '{text}': expected 25..=200 (optional '%'), 0.25..=2.0, or 'native'"
        )
    };
    if let Some(pct_str) = trimmed.strip_suffix('%') {
        let v: f32 = pct_str.trim().parse().map_err(|_| err())?;
        if !v.is_finite() || !(25.0..=200.0).contains(&v) {
            return Err(err());
        }
        return Ok(v / 100.0);
    }
    let v: f32 = trimmed.parse().map_err(|_| err())?;
    if !v.is_finite() {
        return Err(err());
    }
    if (0.25..=2.0).contains(&v) {
        Ok(v)
    } else if (25.0..=200.0).contains(&v) {
        Ok(v / 100.0)
    } else {
        Err(err())
    }
}

pub(crate) fn parse_game(text: &str) -> Result<mandrake_tag::tfl::Game, String> {
    text.parse()
        .map_err(|_| format!("unknown game '{text}' (expected soulblighter, tfl, or myth3)"))
}

pub(super) fn parse_world_point(text: &str) -> Result<(i32, i32), String> {
    let parts = text
        .split(',')
        .map(|t| t.trim().parse::<i32>().map_err(|e| format!("{t}: {e}")))
        .collect::<Result<Vec<_>, _>>()?;
    match parts[..] {
        [x, y] => Ok((x, y)),
        _ => Err("two integers in world units (512 per cell), as X,Y".to_owned()),
    }
}

pub(super) fn parse_fog_color(text: &str) -> Result<[f32; 3], String> {
    let parts = text
        .split(',')
        .map(|t| t.trim().parse::<f32>().map_err(|e| format!("{t}: {e}")))
        .collect::<Result<Vec<_>, _>>()?;
    match parts[..] {
        [r, g, b] if parts.iter().all(|v| (0.0..=1.0).contains(v)) => Ok([r, g, b]),
        _ => Err("three numbers from 0 to 1, as R,G,B".to_owned()),
    }
}

pub(super) fn parse_fog_share(text: &str) -> Result<f32, String> {
    match text.trim().parse::<f32>() {
        Ok(v) if (0.0..=1.0).contains(&v) => Ok(v),
        _ => Err("a number from 0 to 1".to_owned()),
    }
}

pub(super) fn parse_fog_softness(text: &str) -> Result<f32, String> {
    match text.trim().parse::<f32>() {
        Ok(v) if v > 0.0 && v <= 1.0 => Ok(v),
        _ => Err("a number above 0, up to 1".to_owned()),
    }
}

pub(super) fn parse_sun_softness(text: &str) -> Result<f32, String> {
    match text.trim().parse::<f32>() {
        Ok(v) if (0.0..=3.0).contains(&v) => Ok(v),
        _ => Err("a number from 0 to 3".to_owned()),
    }
}

pub(crate) fn parse_night_brightness(text: &str) -> Result<i16, String> {
    mandrake_conf::parse_night_brightness_str(text).ok_or_else(|| {
        format!(
            "invalid night brightness '{text}': expected integer percent from {} to {}",
            mandrake_conf::NIGHT_BRIGHTNESS_MIN,
            mandrake_conf::NIGHT_BRIGHTNESS_MAX
        )
    })
}

pub(crate) fn parse_ambient_color(text: &str) -> Result<[f32; 3], String> {
    let parts = text
        .split(',')
        .map(|t| t.trim().parse::<f32>().map_err(|e| format!("{t}: {e}")))
        .collect::<Result<Vec<_>, _>>()?;
    match parts[..] {
        [r, g, b] if parts.iter().all(|v| (0.0..=1.0).contains(v)) => Ok([r, g, b]),
        _ => Err("three numbers from 0 to 1, as R,G,B".to_owned()),
    }
}
