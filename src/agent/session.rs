use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use serde::Serialize;

use super::{AgentKind, detect_agent, env_non_empty};

#[derive(Subcommand)]
pub enum Commands {
    /// Print the current agent session ID
    Whoami,
    /// Locate the trajectory (session) file for the current or specified session
    #[command(alias = "trajectory")]
    Traj {
        /// Session ID (omit to use the current agent session)
        session: Option<String>,

        /// Coding agent to target (default: auto-detect)
        #[arg(short, long, value_enum)]
        agent: Option<AgentKind>,

        /// Output structured metadata as JSON
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct TrajectoryInfo {
    pub agent: AgentKind,
    pub session_id: String,
    pub path: PathBuf,
}

pub fn dispatch(command: Commands) -> Result<()> {
    match command {
        Commands::Whoami => {
            println!("{}", detect_agent()?.session_id()?);
            Ok(())
        }
        Commands::Traj {
            session,
            agent,
            json,
        } => {
            let agent = match agent {
                Some(agent) => agent,
                None => detect_agent()?,
            };
            let info = find_trajectory(agent, session.as_deref())?;
            if json {
                println!("{}", serde_json::to_string_pretty(&info)?);
            } else {
                println!("{}", info.path.display());
            }
            Ok(())
        }
    }
}

pub fn find_trajectory(agent: AgentKind, explicit_session: Option<&str>) -> Result<TrajectoryInfo> {
    if matches!(explicit_session, Some("")) {
        bail!("session ID must not be empty");
    }

    // Fast path for Pi: PI_SESSION_FILE is set in LLM shell tools and works with --session-dir.
    if agent == AgentKind::Pi
        && let Some(path) = env_non_empty("PI_SESSION_FILE").map(PathBuf::from)
        && path.is_file()
    {
        match explicit_session {
            None => {
                let session_id = env_non_empty("PI_SESSION_ID")
                    .or_else(|| {
                        path.file_name()?
                            .to_str()?
                            .strip_suffix(".jsonl")?
                            .rsplit_once('_')
                            .filter(|(_, id)| !id.is_empty())
                            .map(|(_, id)| id.to_owned())
                    })
                    .context("PI_SESSION_ID is not set and could not be inferred from PI_SESSION_FILE")?;
                return Ok(TrajectoryInfo {
                    agent,
                    session_id,
                    path,
                });
            }
            Some(id)
                if path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|name| name.ends_with(&format!("_{id}.jsonl"))) =>
            {
                return Ok(TrajectoryInfo {
                    agent,
                    session_id: id.to_owned(),
                    path,
                });
            }
            Some(_) => {}
        }
    }

    let session_id = match explicit_session {
        Some(id) => id.to_owned(),
        None => agent.session_id()?,
    };

    let path = match agent {
        AgentKind::ClaudeCode => {
            let base = env_dir_or_home(Some("CLAUDE_CONFIG_DIR"), ".claude")?;
            find_claude_code(&base, &session_id)?
        }
        AgentKind::Codex => {
            let base = env_dir_or_home(Some("CODEX_HOME"), ".codex")?;
            find_codex(&base, &session_id)?
        }
        AgentKind::Antigravity => {
            let base = env_dir_or_home(Some("ANTIGRAVITY_APP_DATA_DIR"), ".gemini/antigravity-cli")?;
            let logs = base
                .join("brain")
                .join(&session_id)
                .join(".system_generated/logs");
            let full = logs.join("transcript_full.jsonl");
            let compact = logs.join("transcript.jsonl");
            if full.is_file() {
                full
            } else if compact.is_file() {
                compact
            } else {
                bail!(
                    "no {agent} session file found for session '{session_id}' (expected {})",
                    full.display()
                );
            }
        }
        AgentKind::Pi => {
            let base = env_dir_or_home(None, ".pi/agent/sessions")?;
            let suffix = format!("_{session_id}.jsonl");
            let mut matches = Vec::new();
            walk_matching_files(&base, &|name| name.ends_with(&suffix), &mut matches);
            select_single_match(agent, &session_id, matches, &base.display().to_string())?
        }
    };

    Ok(TrajectoryInfo {
        agent,
        session_id,
        path,
    })
}

fn env_dir_or_home(var: Option<&str>, default_subpath: &str) -> Result<PathBuf> {
    if let Some(dir) = var.and_then(env_non_empty) {
        return Ok(PathBuf::from(dir));
    }
    Ok(dirs::home_dir()
        .context("could not determine home directory")?
        .join(default_subpath))
}

fn find_claude_code(base_dir: &Path, session_id: &str) -> Result<PathBuf> {
    let projects_dir = base_dir.join("projects");
    let filename = format!("{session_id}.jsonl");
    let mut matches = Vec::new();

    if let Ok(entries) = fs::read_dir(&projects_dir) {
        for entry in entries.flatten() {
            let candidate = entry.path().join(&filename);
            if candidate.is_file() {
                matches.push(candidate);
            }
        }
    }

    select_single_match(
        AgentKind::ClaudeCode,
        session_id,
        matches,
        &projects_dir.display().to_string(),
    )
}

fn find_codex(base_dir: &Path, session_id: &str) -> Result<PathBuf> {
    let sessions_dir = base_dir.join("sessions");
    let archived_dir = base_dir.join("archived_sessions");
    let suffix = format!("-{session_id}.jsonl");
    let mut matches = Vec::new();

    let matcher = |name: &str| name.starts_with("rollout-") && name.ends_with(&suffix);
    walk_matching_files(&sessions_dir, &matcher, &mut matches);
    walk_matching_files(&archived_dir, &matcher, &mut matches);

    let searched = format!("{} or {}", sessions_dir.display(), archived_dir.display());
    select_single_match(AgentKind::Codex, session_id, matches, &searched)
}

fn walk_matching_files(root: &Path, matches_name: &impl Fn(&str) -> bool, out: &mut Vec<PathBuf>) {
    if !root.is_dir() {
        return;
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                stack.push(path);
            } else if file_type.is_file() && entry.file_name().to_str().is_some_and(matches_name) {
                out.push(path);
            }
        }
    }
}

fn select_single_match(
    agent: AgentKind,
    session_id: &str,
    mut matches: Vec<PathBuf>,
    searched: &str,
) -> Result<PathBuf> {
    matches.sort();
    match matches.len() {
        0 => bail!("no {agent} session file found for session '{session_id}' under {searched}"),
        1 => Ok(matches.pop().unwrap()),
        _ => {
            let list = matches
                .iter()
                .map(|p| format!("  {}", p.display()))
                .collect::<Vec<_>>()
                .join("\n");
            bail!("ambiguous {agent} session '{session_id}'; multiple files matched:\n{list}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(path: &Path) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, "{}\n").unwrap();
    }

    #[test]
    fn errors_on_missing_and_ambiguous_match() {
        let tmp = tempfile::tempdir().unwrap();
        let err = find_claude_code(tmp.path(), "missing-id").unwrap_err();
        assert!(err.to_string().contains("no claude-code session file found"));

        let id = "dup-id";
        touch(&tmp.path().join(format!("projects/proj-a/{id}.jsonl")));
        touch(&tmp.path().join(format!("projects/proj-b/{id}.jsonl")));
        let err = find_claude_code(tmp.path(), id).unwrap_err();
        assert!(err.to_string().contains("ambiguous claude-code session"));
    }

    #[test]
    fn finds_codex_session_in_sessions_and_archived() {
        let tmp = tempfile::tempdir().unwrap();
        let active_id = "019c0000-1111-7222-8333-444444444444";
        let archived_id = "019c0000-5555-7666-8777-888888888888";

        let active_path = tmp.path().join(format!(
            "sessions/2026/12/14/rollout-2026-12-14T12-00-00-{active_id}.jsonl"
        ));
        let archived_path = tmp.path().join(format!(
            "archived_sessions/2026/11/01/rollout-2026-11-01T09-30-00-{archived_id}.jsonl"
        ));
        touch(&active_path);
        touch(&archived_path);

        assert_eq!(find_codex(tmp.path(), active_id).unwrap(), active_path);
        assert_eq!(
            find_codex(tmp.path(), archived_id).unwrap(),
            archived_path
        );
    }
}
