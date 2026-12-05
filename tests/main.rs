//! Every integration test, built as one test program (rust-fs-core#544):
//! one link instead of one per file. Each former tests/*.rs is a module;
//! a file gated on a feature keeps its own #![cfg(...)].
//! scripts/check-test-modules.sh fails when a tests/*.rs is not listed here.

mod common;
#[path = "common/files.rs"]
mod files;
#[cfg(any(feature = "oracle", feature = "windows-oracle"))]
mod oracle;
#[cfg(feature = "cli")]
#[path = "common/process.rs"]
mod process;
mod support;

mod boot_signature;
mod cli;
mod cli_independent;
mod damaged_folder;
mod format_oracle;
mod independent_validation;
mod layers_conformance;
mod layers_oracle;
mod mkfs;
mod read_only_contract;
mod windows_oracle;
mod write_free_links;
mod write_ops;
mod write_oracle;
mod write_order;
mod write_refused;
mod write_safety;
