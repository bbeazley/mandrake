pub mod catalog;
pub mod linter;
pub mod preset;
pub mod scene;
pub mod tag_editor;

pub use catalog::{
    CORE_M2_GROUPS, M2Catalog, M2CatalogEntry, M2GroupSummary, M2MapEntry, M2PluginProject,
    M2TagOrigin, group_label, make_m2_entry_tag,
};
pub use linter::{
    M2LintCategory, M2LintIssue, M2LintReport, M2LintSeverity, M2LintTarget, lint_m2_mesh,
};
pub use preset::{
    M2PresetFogMode, M2PresetState, PresetDiagnostic, PresetSeverity, PresetValidationReport,
    build_m2_play_command, validate_preset_toml_strict,
};
pub use scene::{M2PickedMarker, M2SceneStats, M2ViewportScene};
pub use tag_editor::{M2TagEditorKind, M2TagEditorSession};
