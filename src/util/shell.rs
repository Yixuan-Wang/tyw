use std::path::Path;

use clap::ValueEnum;

use super::process;

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum ShellKind {
    Sh,
    Bash,
    Zsh,
    Fish,
    #[value(alias = "powershell")]
    Pwsh,
}

/// Detect the shell of the parent process.
///
/// Checks the parent process executable first, then falls back to `$SHELL`.
pub fn detect_shell() -> Option<ShellKind> {
    process::get_parent_process()
        .and_then(|proc| proc.exe_name().and_then(parse_shell_name))
        .or_else(|| parse_shell_name(&std::env::var("SHELL").ok()?))
}

fn parse_shell_name(path: &str) -> Option<ShellKind> {
    let name = Path::new(path).file_name().and_then(|n| n.to_str())?;
    let name = name.strip_prefix('-').unwrap_or(name);
    ShellKind::from_str(name, false).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_names() {
        assert_eq!(parse_shell_name("-zsh"), Some(ShellKind::Zsh));
        assert_eq!(parse_shell_name("/bin/bash"), Some(ShellKind::Bash));
        assert_eq!(parse_shell_name("fish"), Some(ShellKind::Fish));
        assert_eq!(parse_shell_name("/usr/bin/python"), None);
    }
}
