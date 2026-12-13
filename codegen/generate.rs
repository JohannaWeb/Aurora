//! Emits the Rust side of interface members: a trait per interface that the
//! hand-written `Dom` type implements, plus V8 callbacks that brand-check
//! `this`, convert arguments per WebIDL and convert the result back.

#[path = "generate/dictionary.rs"]
mod dictionary;
#[path = "generate/members.rs"]
mod members;
#[path = "generate/types.rs"]
mod types;

pub use dictionary::dictionary;
pub use members::{members, mixin_trait};
#[allow(unused_imports)]
pub use types::snake_case;
