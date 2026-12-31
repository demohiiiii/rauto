#![forbid(unsafe_code)]

//! Template and profile domain crate.

pub mod content;
pub mod interactive;
pub(crate) mod json_template;
pub mod redaction;
#[cfg(feature = "server")]
pub(crate) mod schema;
pub use crate::renderer;

pub use content::{
    CustomTextfsmMapping, CustomTextfsmTemplate, ParsedOutputSheet, ResolvedCustomTextfsmTemplate,
    StoredContent,
};
