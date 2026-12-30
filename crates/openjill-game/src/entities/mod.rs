//! Per-type object and background entity implementations plus the factories
//! that materialise them from JN and DMA data.
//!
//! The factories are the single entry point used by `LevelScreen` to turn
//! parsed JN objects and DMA-named background cells into the trait-object
//! values it iterates each tick.  Unrecognised object types fall through to
//! [`objects::stub::StubObjectEntity`], which logs the missing type once and
//! otherwise behaves as a no-op so missing managers cannot crash the level
//! loop.  Unrecognised DMA names fall through to
//! [`backgrounds::standard::StdBackgroundEntity`], the solid/passthrough cell
//! handler that mirrors the Java reference's default background manager.

pub mod backgrounds;
pub mod objects;

pub use backgrounds::make_background_entity;
pub use objects::make_object_entity;
