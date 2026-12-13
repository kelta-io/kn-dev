//! Durable, purpose-bound Identity delivery (approved p2/17).
//!
//! A sealed intent owns one immutable Notify request. Queue events carry identities only;
//! retry never reconstructs a credential-bearing request or chooses a new recipient.

pub mod automatic;
pub mod commands;
pub mod crypto;
pub mod dispatch;
pub mod fence;
pub mod manual;
pub mod node;
pub mod notices;
pub mod notify;
pub mod quarantine;
pub mod queue;
pub mod redeem;
pub mod store;
pub mod trigger;
pub mod work;
pub mod worker;
