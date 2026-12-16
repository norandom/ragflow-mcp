//! The installer and the updater of the binary: the commands `setup` and `update`.
//!
//! They are written after the spec in `.kiro/specs/agent-setup`: a menu that installs the
//! server into the agents it finds, with a review of every change and an install record,
//! a test of the model for query deepening, and an update from a signed release. The
//! modules are filled in task by task; this root only declares them.
//!
//! - [`edit`]: the editing of configuration files, comment-preserving.
//! - [`fsx`]: the atomic write, the backup and the files for the owner only.
//! - [`model_check`]: the test of the model of query deepening, one small call.
//! - [`record`]: the install record and its journal API.
//! - [`record_check`]: the result of a check, as the record keeps it.
//! - [`record_drift`]: the comparison with the files on disk, the recovery after an interruption.
//! - [`record_store`]: where the record lives, its load and its atomic save.
//! - [`record_types`]: the validated value types of the record.
//! - [`running`]: whether another process still runs the program.
//! - [`user_path`]: the folder of the binary on the user's `PATH`.

pub mod edit;
pub mod fsx;
pub mod model_check;
pub mod record;
pub mod record_check;
pub mod record_drift;
pub mod record_store;
pub mod record_types;
pub mod running;
pub mod user_path;
