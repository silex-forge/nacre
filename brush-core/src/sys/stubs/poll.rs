//! Stub file descriptor polling utilities for platforms without poll support.

use std::time::Duration;

use crate::openfiles::OpenFile;

/// Stub implementation that always returns an unsupported error.
///
/// Timeout-based reading is not supported on this platform.
pub fn poll_for_input(_file: &OpenFile, _timeout: Duration) -> std::io::Result<bool> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "poll-based timeout is not supported on this platform",
    ))
}

/// Waits until a read that just failed with [`std::io::ErrorKind::WouldBlock`]
/// is worth trying again. Here, that lets the other tasks run (on platforms
/// with in-memory pipes, the one writing to the pipe).
///
/// # Arguments
///
/// * `_deadline` - When the caller stops waiting; it checks that by itself
///   each time around.
pub async fn wait_for_input(_deadline: Option<std::time::Instant>) {
    tokio::task::yield_now().await;
}

/// Lets what a builtin has just written reach its reader before it writes
/// more. Here, that only lets the other tasks run.
pub async fn wait_for_output() {
    tokio::task::yield_now().await;
}
