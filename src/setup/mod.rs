//! The installer and the updater of the binary: the commands `setup` and `update`.
//!
//! They are written after the spec in `.kiro/specs/agent-setup`: a menu that installs the
//! server into the agents it finds, with a review of every change and an install record,
//! a test of the model for query deepening, and an update from a signed release. The
//! modules are filled in task by task; this root only declares them.
//!
//! - [`edit`]: the editing of configuration files, comment-preserving.
//! - [`fsx`]: the atomic write, the backup and the files for the owner only.

pub mod edit;
pub mod fsx;
