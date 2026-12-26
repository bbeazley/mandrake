mod lpgr;
mod monster;
mod prgr;
mod projectile;
mod scenery;
mod undo;
mod unit;
mod widgets;

use mandrake_tag::m3::M3_DAMAGE_TYPES;

pub const DAMAGE_TYPE_OPTIONS: &[(i16, &str)] = M3_DAMAGE_TYPES;

pub use lpgr::LpgrEditorState;
pub use monster::MonsterEditorState;
pub use prgr::ProjectileGroupEditorState;
pub use projectile::ProjectileEditorState;
pub use scenery::SceneryEditorState;
pub use undo::{EditableTagBuffer, TagEditUndo, active_continuous_widget_id};
pub use unit::UnitEditorState;
