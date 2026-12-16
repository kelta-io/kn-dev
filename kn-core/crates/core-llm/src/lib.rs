//! The LLM step, the pure part (kn-dev spec p10/12): [`template`] (R6, R7), [`cost`] (R18),
//! [`request`] (R32), [`protocols`] (R3), [`output`] (R13) and [`errors`] (R14). No database, no
//! HTTP and no secret: the flow tool in kn-core calls these around its one outbound call.

pub mod cost;
pub mod errors;
pub mod output;
pub mod protocols;
pub mod request;
pub mod template;
