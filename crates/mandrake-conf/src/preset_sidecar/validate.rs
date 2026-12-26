use std::fmt;
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};

use crate::controls::Diagnostic;

use super::parse::{parse_preset_file, table_key_line};
use super::{MAX_PRESET_FILE_BYTES, SCHEMA_VERSION, is_strict_checksum_hex, parse_checksum_hex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresetValidationMode {
    Normal,
    Strict,
}

impl PresetValidationMode {
    pub const fn from_strict(strict: bool) -> Self {
        if strict { Self::Strict } else { Self::Normal }
    }

    pub const fn is_strict(self) -> bool {
        matches!(self, Self::Strict)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresetSeverity {
    Error,
    Warning,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresetDiagnostic {
    pub severity: PresetSeverity,
    pub source: String,
    pub line: Option<usize>,
    pub message: String,
}

impl PresetDiagnostic {
    pub const fn is_error(&self) -> bool {
        matches!(self.severity, PresetSeverity::Error)
    }

    pub const fn is_warning(&self) -> bool {
        matches!(self.severity, PresetSeverity::Warning)
    }

    pub fn to_diagnostic(&self) -> Diagnostic {
        Diagnostic {
            source: self.source.clone(),
            line: self.line,
            message: self.message.clone(),
        }
    }
}

impl fmt::Display for PresetDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let level = match self.severity {
            PresetSeverity::Error => "error",
            PresetSeverity::Warning => "warning",
        };
        match self.line {
            Some(line) => write!(f, "{}:{line}: {level}: {}", self.source, self.message),
            None => write!(f, "{}: {level}: {}", self.source, self.message),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PresetCheckResult {
    pub diagnostics: Vec<PresetDiagnostic>,
}

impl PresetCheckResult {
    pub fn error_count(&self) -> usize {
        self.diagnostics.iter().filter(|d| d.is_error()).count()
    }

    pub fn warning_count(&self) -> usize {
        self.diagnostics.iter().filter(|d| d.is_warning()).count()
    }

    pub fn is_ok(&self, mode: PresetValidationMode) -> bool {
        self.error_count() == 0 && (!mode.is_strict() || self.warning_count() == 0)
    }

    pub fn is_valid_normal(&self) -> bool {
        self.is_ok(PresetValidationMode::Normal)
    }

    pub fn is_valid_strict(&self) -> bool {
        self.is_ok(PresetValidationMode::Strict)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PresetCheckReport {
    pub files_checked: usize,
    pub diagnostics: Vec<PresetDiagnostic>,
}

impl PresetCheckReport {
    pub fn error_count(&self) -> usize {
        self.diagnostics.iter().filter(|d| d.is_error()).count()
    }

    pub fn warning_count(&self) -> usize {
        self.diagnostics.iter().filter(|d| d.is_warning()).count()
    }

    pub fn is_ok(&self, mode: PresetValidationMode) -> bool {
        self.error_count() == 0 && (!mode.is_strict() || self.warning_count() == 0)
    }

    pub fn write_report(
        &self,
        mode: PresetValidationMode,
        out: &mut dyn std::io::Write,
        err: &mut dyn std::io::Write,
    ) -> i32 {
        for diag in &self.diagnostics {
            let _ = writeln!(err, "{diag}");
        }
        if self.is_ok(mode) {
            let warnings = self.warning_count();
            if warnings == 0 {
                let _ = writeln!(out, "OK: checked {} preset file(s)", self.files_checked);
            } else {
                let _ = writeln!(
                    out,
                    "OK: checked {} preset file(s) ({warnings} warning(s))",
                    self.files_checked
                );
            }
            0
        } else {
            let _ = writeln!(
                err,
                "FAILED: checked {} preset file(s): {} error(s), {} warning(s)",
                self.files_checked,
                self.error_count(),
                self.warning_count()
            );
            1
        }
    }
}

fn is_warning_diagnostic(message: &str) -> bool {
    message.contains("unknown key `")
        || message.contains("is newer than supported version")
        || message.contains("landscape_file is not supported in embedded plugin presets")
        || message.starts_with("duplicate lighting map table ")
        || message.starts_with("duplicate projectile lighting table ")
}

pub fn validate_preset_toml_strict(text: &str, source: &str) -> PresetCheckResult {
    validate_preset_text(text, source, PresetValidationMode::Strict)
}

pub fn validate_preset_text(
    text: &str,
    source: &str,
    mode: PresetValidationMode,
) -> PresetCheckResult {
    let strict = mode.is_strict();
    let mut diagnostics = Vec::new();
    let push = |out: &mut Vec<PresetDiagnostic>,
                severity: PresetSeverity,
                line: Option<usize>,
                message: String| {
        out.push(PresetDiagnostic {
            severity,
            source: source.to_owned(),
            line,
            message,
        });
    };

    if text.len() > MAX_PRESET_FILE_BYTES {
        push(
            &mut diagnostics,
            PresetSeverity::Error,
            None,
            format!(
                "preset file exceeds maximum size of {MAX_PRESET_FILE_BYTES} bytes ({} bytes)",
                text.len()
            ),
        );
        return PresetCheckResult { diagnostics };
    }

    let (parsed, file_diags) = parse_preset_file(text, source);
    let all_raw = file_diags
        .common
        .into_iter()
        .chain(file_diags.lighting)
        .chain(file_diags.fog)
        .chain(file_diags.water)
        .chain(file_diags.projectile_lighting);

    for diagnostic in all_raw {
        if strict
            && diagnostic
                .message
                .contains("is newer than supported version")
        {
            continue;
        }
        let severity = if is_warning_diagnostic(&diagnostic.message) {
            PresetSeverity::Warning
        } else {
            PresetSeverity::Error
        };
        diagnostics.push(PresetDiagnostic {
            severity,
            source: diagnostic.source,
            line: diagnostic.line,
            message: diagnostic.message,
        });
    }

    if strict && let Ok(doc) = toml_edit::Document::parse(text.to_owned()) {
        let root = doc.as_table();

        match parsed.schema_version {
            Some(SCHEMA_VERSION) => {}
            Some(other) => {
                push(
                    &mut diagnostics,
                    PresetSeverity::Error,
                    table_key_line(root, "schema_version", text),
                    format!(
                        "strict mode requires `schema_version = {SCHEMA_VERSION}` (got {other})"
                    ),
                );
            }
            None if !root.contains_key("schema_version") => {
                push(
                    &mut diagnostics,
                    PresetSeverity::Error,
                    None,
                    format!("missing required `schema_version = {SCHEMA_VERSION}`"),
                );
            }
            None => {}
        }

        match root.get("meta") {
            None => {
                push(
                    &mut diagnostics,
                    PresetSeverity::Error,
                    None,
                    "missing required `[meta]` table with non-empty `author`".to_owned(),
                );
            }
            Some(meta_item) => {
                if let Some(meta_tbl) = meta_item.as_table_like() {
                    match meta_tbl.get("author") {
                        None => {
                            push(
                                &mut diagnostics,
                                PresetSeverity::Error,
                                table_key_line(root, "meta", text),
                                "[meta]: missing required non-empty `author`".to_owned(),
                            );
                        }
                        Some(author_item) => {
                            if let Some(author) = author_item.as_str()
                                && author.trim().is_empty()
                            {
                                push(
                                    &mut diagnostics,
                                    PresetSeverity::Error,
                                    table_key_line(meta_tbl, "author", text),
                                    "[meta]: `author` must be a non-empty string".to_owned(),
                                );
                            }
                        }
                    }
                }
            }
        }

        if let Some(game_item) = root.get("game")
            && let Some(raw_game) = game_item.as_str()
        {
            let trimmed = raw_game.trim();
            let accepted_non_strict = trimmed.eq_ignore_ascii_case("myth2")
                || trimmed.eq_ignore_ascii_case("soulblighter")
                || trimmed.eq_ignore_ascii_case("tfl");
            if accepted_non_strict && raw_game != "myth2" && raw_game != "tfl" {
                push(
                    &mut diagnostics,
                    PresetSeverity::Error,
                    table_key_line(root, "game", text),
                    "strict mode requires `game` to be lowercase \"myth2\" or \"tfl\"".to_owned(),
                );
            }
        }

        if let Some(item) = root.get("plugins")
            && let Some(arr) = item.as_array()
            && arr.is_empty()
        {
            push(
                &mut diagnostics,
                PresetSeverity::Error,
                table_key_line(root, "plugins", text),
                "strict mode requires `plugins` to be a non-empty array when present".to_owned(),
            );
        }

        if let Some(item) = root.get("checksums")
            && let Some(arr) = item.as_array()
        {
            let at = table_key_line(root, "checksums", text);
            if arr.is_empty() {
                push(
                    &mut diagnostics,
                    PresetSeverity::Error,
                    at,
                    "strict mode requires `checksums` to be a non-empty array when present"
                        .to_owned(),
                );
            } else {
                for v in arr.iter() {
                    if let Some(s) = v.as_str()
                        && parse_checksum_hex(s).is_some()
                        && !is_strict_checksum_hex(s)
                    {
                        push(
                            &mut diagnostics,
                            PresetSeverity::Error,
                            at,
                            format!(
                                "strict mode requires `checksums` entries to be \"0x\" + 8 hex digits (got \"{s}\")"
                            ),
                        );
                    }
                }
            }
        }

        if !parsed.has_any_scope_entry() {
            let scope_line = table_key_line(root, "plugin", text)
                .or_else(|| table_key_line(root, "plugins", text))
                .or_else(|| table_key_line(root, "checksums", text));
            push(
                &mut diagnostics,
                PresetSeverity::Error,
                scope_line,
                "strict mode requires at least one valid `plugin`, `plugins`, or `checksums` target"
                    .to_owned(),
            );
        }

        for shorthand in ["map", "proj", "ligh", "tfl"] {
            if root.contains_key(shorthand) {
                push(
                    &mut diagnostics,
                    PresetSeverity::Error,
                    table_key_line(root, shorthand, text),
                    format!(
                        "legacy shorthand table `[{shorthand}]` is not allowed in strict mode; \
                         use `[lighting.*]` or `[projectile_lighting.*]` instead"
                    ),
                );
            }
        }
    }

    diagnostics.sort_by_key(|d| d.line.unwrap_or(0));
    PresetCheckResult { diagnostics }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn validate_preset_file(path: &Path, mode: PresetValidationMode) -> PresetCheckResult {
    let source = path.display().to_string();
    let error = |message: String| PresetCheckResult {
        diagnostics: vec![PresetDiagnostic {
            severity: PresetSeverity::Error,
            source: source.clone(),
            line: None,
            message,
        }],
    };

    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) => return error(format!("cannot read preset file: {e}")),
    };
    if !meta.is_file() {
        return error("preset path is not a regular file".to_owned());
    }
    if meta.len() > MAX_PRESET_FILE_BYTES as u64 {
        return error(format!(
            "preset file exceeds maximum size of {MAX_PRESET_FILE_BYTES} bytes ({} bytes)",
            meta.len()
        ));
    }

    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => return error(format!("cannot read preset file: {e}")),
    };
    validate_preset_text(&text, &source, mode)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn check_preset_paths(paths: &[PathBuf], mode: PresetValidationMode) -> PresetCheckReport {
    let mut report = PresetCheckReport {
        files_checked: paths.len(),
        diagnostics: Vec::new(),
    };
    for path in paths {
        let result = validate_preset_file(path, mode);
        report.diagnostics.extend(result.diagnostics);
    }
    report
}
