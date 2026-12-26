use crate::conf::DEFAULT_NAME;
use mandrake_conf::{DEFAULT_CONF_TOML, Moved, TablePath, nested};
use std::path::Path;

pub fn with_new_look_keys(text: &str) -> Option<(String, Vec<Moved>)> {
    match mandrake_conf::with_new_look_keys(text) {
        Ok(result) => result,
        Err(e) => {
            eprintln!("settings: the old keys can't be converted ({e}); they are not read");
            None
        }
    }
}

pub fn old_keys_notice(path: &Path, moved: &[Moved], written: bool) -> String {
    let what: Vec<String> = moved
        .iter()
        .map(|(old, new)| match new {
            Some(new) => format!("{old} is now {new}"),
            None => format!("{old} is dropped (the new key is set)"),
        })
        .collect();
    let done = if written {
        "rewritten in place"
    } else {
        "read so; the file is rewritten the next time the client starts in a window with it"
    };
    format!(
        "settings: {}: old keys: {} ([display] fog, lighting and detail_shadows are both games'; \
         [display.tfl] smoothing and hover_frames TFL's); {done}",
        path.display(),
        what.join(", ")
    )
}

const OLD_FILES: [(&str, TablePath); 7] = [
    ("interface.toml", &["interface"]),
    ("controls.toml", &["controls"]),
    ("fog.toml", &["fog"]),
    ("lighting.toml", &["lighting"]),
    ("water.toml", &["water"]),
    ("settings.toml", &["display"]),
    ("tfl/controls.toml", &["tfl", "controls"]),
];

pub fn migrated(folder: &Path) -> Option<(String, Vec<&'static str>)> {
    let mut out = String::from(
        "# Myth II source port settings, built once from the old files of this folder,\n\
         # which are no longer read. mandrake --write-default-conf FILE writes every setting with\n\
         # its shipped value and comments.\n",
    );
    let mut taken = Vec::new();
    for (name, table) in OLD_FILES {
        let path = folder.join(name);
        let Ok(text) = crate::config_store::read_to_string(&path) else {
            continue;
        };
        match nested(&text, table) {
            Some(part) => {
                out.push_str(&format!("\n# From {name}.\n"));
                out.push_str(&part);
                taken.push(name);
            }
            None => eprintln!(
                "settings: {}: not TOML; left out of {DEFAULT_NAME}",
                path.display()
            ),
        }
    }
    if taken.is_empty() {
        return None;
    }
    if toml_edit::Document::parse(out.clone()).is_err() {
        eprintln!("settings: the old files don't make one {DEFAULT_NAME}; not built");
        return None;
    }
    Some((out, taken))
}

pub fn migrate(conf: Option<&Path>) {
    if conf.is_some() {
        return;
    }
    let (Some(path), Some(folder)) = (super::default_path(), crate::user_dirs::config_dir()) else {
        return;
    };
    if crate::config_store::is_file(&path) {
        return;
    }
    let Some((text, taken)) = migrated(&folder) else {
        return;
    };
    match crate::config_store::write(&path, &text) {
        Ok(()) => println!(
            "settings: built {} from {} (they are no longer read; they stay where they are)",
            path.display(),
            taken.join(", ")
        ),
        Err(e) => eprintln!("settings: cannot write {}: {e}", path.display()),
    }
}

pub fn write_defaults(path: &Path) -> std::io::Result<()> {
    crate::config_store::write(path, DEFAULT_CONF_TOML)
}
