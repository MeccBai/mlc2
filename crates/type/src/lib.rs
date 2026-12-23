//! Type inference and compatibility rules over the shared compiler model.
pub use mlc_core::*;
mod compare;
pub use compare::{TypeCheck, same_argument, type_check, unqualified_index};
mod properties;
pub use properties::{contains_atomic, has_res, non_send_resource};
pub mod application;
pub mod infer;
pub mod scalar;

mod layout;
pub use layout::{TypeLayout, UnitLayout, VariantLayout};
mod operations;
pub use operations::{TypeGeometry, TypeOps, UnitGeometry};
pub mod projection;
