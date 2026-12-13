//! Custom domains to a node (kn-dev spec p9/10): the host's shape and the reserved hosts
//! ([`host`]), the proof shared with slice 09 ([`proof`], over the small TXT client [`dns`]), and
//! the one-holder claim on the platform table `custom_host` ([`claim`]).

pub mod acme;
pub mod claim;
pub mod dns;
pub mod host;
pub mod proof;
