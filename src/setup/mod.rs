//! The installer and the updater of the binary: the commands `setup` and `update`.
//!
//! They are written after the spec in `.kiro/specs/agent-setup`: a menu that installs the
//! server into the agents it finds, with a review of every change and an install record,
//! a test of the model for query deepening, and an update from a signed release. The
//! modules are filled in task by task; this root only declares them.
//!
//! - [`agents`]: the trait of the agents, their environment and their problems.
//! - [`check`]: the functional check over MCP: its tools, its steps, their outcomes and its note.
//! - [`check_agent`]: the check of one agent: the registration, the session, its own command.
//! - [`check_registration`]: the registration of the server read back from an agent's file.
//! - [`check_session`]: the session over MCP, started as the entry of an agent says.
//! - [`check_text`]: every sentence the check of an agent shows.
//! - [`dirs`]: the folders of the user and of the agents, and the fixed places of the installer.
//! - [`download_line`]: the one-line progress indicator of a download, on stderr.
//! - [`edit`]: the editing of configuration files, comment-preserving.
//! - [`fsx`]: the atomic write, the backup and the files for the owner only.
//! - [`model_check`]: the test of the model of query deepening, one small call.
//! - [`plan`]: the plan of a run, its changes and the diff of the review screen.
//! - [`plan_apply`]: the journaled apply of a plan and the rollback of an agent.
//! - [`plan_check`]: the check of an agent's changes before the first write.
//! - [`record`]: the install record and its journal API.
//! - [`record_check`]: the result of a check, as the record keeps it.
//! - [`record_drift`]: the comparison with the files on disk, the recovery after an interruption.
//! - [`record_store`]: where the record lives, its load and its atomic save.
//! - [`record_types`]: the validated value types of the record.
//! - [`release`]: the lookup, the verified download and the install of a release.
//! - [`release_error`]: the refusals of the release chain, with the sentences of the design.
//! - [`release_keys`]: the release signing public keys built into the binary.
//! - [`release_latest`]: the newest stable release.
//! - [`release_local`]: `--release-dir`, a folder served on `127.0.0.1` with the routes of
//!   the GitHub API.
//! - [`release_sums`]: `SHA256SUMS` and its detached signature.
//! - [`release_target`]: the platforms that have a release.
//! - `release_fixtures` (tests only): the signed test releases and a fake GitHub.
//! - [`running`]: whether another process still runs the program.
//! - [`settings`]: the settings file of the server, read and planned as one change.
//! - [`ui`]: the entry of `setup` and of `update`: their arguments, the terminal, the exit
//!   codes and the texts.
//! - [`update_check`]: the notice of an update, looked up once in 24 hours.
//! - [`user_path`]: the folder of the binary on the user's `PATH`.
//! - [`verify`]: the check of every agent after an apply, and the rollback of a failed one.

pub mod agents;
pub mod check;
pub mod check_agent;
pub mod check_registration;
pub mod check_session;
pub mod check_text;
pub mod dirs;
pub mod download_line;
pub mod edit;
pub mod fsx;
pub mod model_check;
pub mod plan;
pub mod plan_apply;
pub mod plan_check;
pub mod record;
pub mod record_check;
pub mod record_drift;
pub mod record_store;
pub mod record_types;
pub mod release;
pub mod release_error;
#[cfg(test)]
pub(crate) mod release_fixtures;
pub mod release_keys;
pub mod release_latest;
pub mod release_local;
pub mod release_sums;
pub mod release_target;
pub mod running;
pub mod settings;
pub mod ui;
pub mod update_check;
pub mod user_path;
pub mod verify;
