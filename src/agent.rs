use anyhow::{Context, Result};
use clap::{Subcommand, ValueEnum};
use serde::Serialize;

use crate::util::process::{self, ProcessInfo};

mod session;

#[derive(Subcommand)]
pub enum Commands {
    /// Manage agent sessions
    #[command(subcommand)]
    Session(session::Commands),
}

pub fn dispatch(command: Commands) -> Result<()> {
    match command {
        Commands::Session(subcommand) => session::dispatch(subcommand),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum AgentKind {
    #[value(alias = "claude")]
    ClaudeCode,
    Codex,
    #[value(alias = "agy")]
    Antigravity,
    Pi,
}

impl AgentKind {
    /// Environment variable holding the agent's session ID.
    pub fn session_id_var(self) -> &'static str {
        match self {
            AgentKind::ClaudeCode => "CLAUDE_CODE_SESSION_ID",
            AgentKind::Codex => "CODEX_THREAD_ID",
            AgentKind::Antigravity => "ANTIGRAVITY_CONVERSATION_ID",
            AgentKind::Pi => "PI_SESSION_ID",
        }
    }

    pub fn session_id(self) -> Result<String> {
        let var = self.session_id_var();
        if let Some(id) = env_non_empty(var) {
            return Ok(id);
        }
        if self == AgentKind::Codex
            && let Some(id) = env_non_empty("CODEX_SESSION_ID")
        {
            return Ok(id);
        }
        anyhow::bail!("{var} is not set");
    }
}

impl std::fmt::Display for AgentKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let pv = self.to_possible_value().expect("all variants are valid");
        f.write_str(pv.get_name())
    }
}

impl std::str::FromStr for AgentKind {
    type Err = String;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        <Self as ValueEnum>::from_str(s, false)
    }
}

pub(crate) fn env_non_empty(var: &str) -> Option<String> {
    std::env::var(var).ok().filter(|v| !v.is_empty())
}

/// Detect the coding agent running this process by walking ancestor processes (nearest first).
pub fn detect_agent() -> Result<AgentKind> {
    match_agent(process::walk_ancestors()).context("not running inside a known coding agent")
}

fn match_agent(ancestors: impl IntoIterator<Item = ProcessInfo>) -> Option<AgentKind> {
    ancestors
        .into_iter()
        .find_map(|proc| match_process(&proc))
}

fn match_process(proc: &ProcessInfo) -> Option<AgentKind> {
    proc.name
        .as_deref()
        .and_then(|name| name.parse().ok())
        .or_else(|| proc.exe_name().and_then(|name| name.parse().ok()))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn fake_process(pid: u32, ppid: Option<u32>, name: &str, exe: &str) -> ProcessInfo {
        ProcessInfo {
            pid,
            ppid,
            exe: Some(PathBuf::from(exe)),
            name: Some(name.to_owned()),
        }
    }

    #[test]
    fn detects_nearest_agent_in_ancestors() {
        let nested = [
            fake_process(30, Some(20), "bash", "/bin/bash"),
            fake_process(20, Some(10), "pi", "/usr/bin/node"),
            fake_process(10, Some(1), "claude", "/usr/local/bin/claude"),
        ];
        assert_eq!(match_agent(nested), Some(AgentKind::Pi));
    }

    #[test]
    fn detects_codex_as_pid_1() {
        let sandbox = [
            fake_process(2, Some(1), "bash", "/bin/bash"),
            fake_process(1, Some(0), "codex", "/usr/local/bin/codex"),
        ];
        assert_eq!(match_agent(sandbox), Some(AgentKind::Codex));
    }

    #[test]
    fn detects_agy_and_claude() {
        assert_eq!(
            match_agent([fake_process(10, Some(1), "agy", "/usr/bin/agy")]),
            Some(AgentKind::Antigravity)
        );
        assert_eq!(
            match_agent([fake_process(
                10,
                Some(1),
                "antigravity",
                "/usr/bin/antigravity"
            )]),
            Some(AgentKind::Antigravity)
        );
        assert_eq!(
            match_agent([fake_process(10, Some(1), "claude", "/usr/bin/claude")]),
            Some(AgentKind::ClaudeCode)
        );
        assert_eq!(
            match_agent([fake_process(10, Some(1), "fish", "/usr/bin/fish")]),
            None
        );
    }
}
