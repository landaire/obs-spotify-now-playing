//! Opens URLs in the default browser.

use std::io;
use std::process::Child;
use std::process::Command;
use std::process::Stdio;

/// Starts the platform URL handler for `url` without waiting for it. The
/// caller reaps the returned child with `try_wait` or `wait`.
pub fn open(url: &str) -> io::Result<Child> {
    command(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
}

#[cfg(target_os = "macos")]
fn command(url: &str) -> Command {
    let mut command = Command::new("/usr/bin/open");
    command.arg(url);
    command
}

// rundll32 takes the URL as one argument; `cmd /c start` would split it at `&`.
#[cfg(windows)]
fn command(url: &str) -> Command {
    let mut command = Command::new("rundll32");
    command.arg("url.dll,FileProtocolHandler").arg(url);
    command
}

#[cfg(all(unix, not(target_os = "macos")))]
fn command(url: &str) -> Command {
    let mut command = Command::new("xdg-open");
    command.arg(url);
    command
}
