//! Lobstah: a local task and session manager for Claude Code. The surfaces: CLI, daemon and their helpers.

pub mod cli;
pub mod current;
pub mod daemon;
pub mod delete_cmd;
pub mod doctor;
pub mod doctor_checks;
pub mod doctor_config;
pub mod doctor_facts;
pub mod doctor_service;
pub mod esc_cmd;
pub mod folder_disk;
mod folder_move;
pub mod folders;
pub mod ids;
pub mod importer;
pub mod installed;
pub mod keep_cmd;
pub mod new_task;
pub mod output;
pub mod paths;
pub mod purge_cmd;
pub mod recover;
pub mod run_cmd;
mod run_send;
mod search_docs;
pub mod secret;
pub mod service;
pub mod setup;
pub mod setup_file;
pub mod setup_io;
pub mod setup_run;
pub mod stop_cmd;
pub mod sync_cmd;
#[cfg(test)]
pub(crate) mod testdir;
pub mod timefmt;
pub mod tmuxconf;
