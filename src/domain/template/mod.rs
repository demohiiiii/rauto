#![forbid(unsafe_code)]

//! Template and profile domain crate.

pub mod content;
pub mod interactive;
pub mod redaction;
pub(crate) mod workflow_publication;
pub use crate::renderer;

pub use content::{
    CustomTextfsmMapping, CustomTextfsmTemplate, ParsedOutputSheet, ResolvedCustomTextfsmTemplate,
    StoredContent,
};
