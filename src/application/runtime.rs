use crate::application::execution::*;

mod context;
mod history;
mod interactive;
mod tx;

#[cfg(feature = "server")]
pub(crate) use context::resolve_render_connection_context_fallback;
#[cfg(all(test, feature = "server"))]
pub(crate) use context::sanitize_rendered_output_for_response;
pub(crate) use context::{
    WebTextfsmParseOptions, build_json_template_context, load_json_template_from_input,
    parse_textfsm_output_optional, render_commands_with_runtime_context,
    render_json_template_value, resolve_runtime_vars_with_connection,
};
pub(crate) use history::{
    normalize_recording_jsonl_for_web_level, persist_auto_recording_history_jsonl,
    persist_history_if_recorded, persist_history_jsonl, record_level_name, resolve_effective_mode,
    session_record_level, to_record_level,
};
#[cfg(feature = "server")]
pub(crate) use interactive::{
    builtin_interactive_template_by_name, normalize_builtin_interactive_template_name,
    parse_builtin_interactive_template_token,
};
pub(crate) use interactive::{
    load_interactive_template_from_input, resolve_interactive_connection_vars,
};
pub(crate) use tx::resolve_tx_workflow_blocks_from_templates;
