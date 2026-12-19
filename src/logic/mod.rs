//! Pure rules, ported from the Tauri version's `src/lib/logic/*.ts`. Nothing
//! here depends on GPUI or touches the backend: every module is plain data
//! in, plain data out, and tested.

pub mod columns;
pub mod format;
pub mod glide;
pub mod keyboard;
pub mod lrc;
pub mod marquee;
pub mod playmode;
pub mod queue;
pub mod reorder;
pub mod resume;
pub mod reveal;
pub mod selection;
pub mod sorting;
