use std::path::{Path, PathBuf};
use std::process::ExitCode;

use mandrake_reports::{ReportsConfig, run_blocking};

const USAGE: &str = "usage: mandrake-reports [CONFIG.toml] [--config PATH] [--listen ADDR]";
const DEFAULT_CONFIG_PATH: &str = "/etc/myth2/reports.toml";

fn main() -> ExitCode {
    match run_cli() {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("mandrake-reports: {msg}");
            ExitCode::FAILURE
        }
    }
}

fn run_cli() -> Result<(), String> {
    let mut config_path: Option<PathBuf> = None;
    let mut listen_override: Option<String> = None;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            "--config" => {
                let val = args
                    .next()
                    .ok_or_else(|| format!("missing path after --config\n{USAGE}"))?;
                config_path = Some(PathBuf::from(val));
            }
            "--listen" => {
                let val = args
                    .next()
                    .ok_or_else(|| format!("missing addr after --listen\n{USAGE}"))?;
                listen_override = Some(val);
            }
            _ if config_path.is_none() && !arg.starts_with('-') => {
                config_path = Some(PathBuf::from(arg));
            }
            _ => return Err(format!("unknown argument {arg:?}\n{USAGE}")),
        }
    }

    let mut config = if let Some(path) = config_path {
        ReportsConfig::load(&path).map_err(|e| e.to_string())?
    } else if let Ok(env_path) = std::env::var("MANDRAKE_REPORTS_CONFIG")
        && !env_path.is_empty()
    {
        ReportsConfig::load(Path::new(&env_path)).map_err(|e| e.to_string())?
    } else if Path::new(DEFAULT_CONFIG_PATH).is_file() {
        ReportsConfig::load(Path::new(DEFAULT_CONFIG_PATH)).map_err(|e| e.to_string())?
    } else {
        ReportsConfig::default()
    };

    if let Some(listen) = listen_override {
        config.listen = listen;
    }

    run_blocking(config).map_err(|e| e.to_string())
}
