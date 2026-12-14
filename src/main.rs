//! Emerald Core — CLI entry point.
//!
//! The actual command tree, argument parsing, and handler bodies live in
//! [`cli`]. This file is deliberately thin so that cargo's incremental
//! compilation does not rebuild the entire CLI surface whenever the
//! top-level `main` changes.

use anyhow::Result;

mod cli;

#[tokio::main]
async fn main() -> Result<()> {
    cli::run().await
}
