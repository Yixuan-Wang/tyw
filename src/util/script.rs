#![allow(dead_code)]

use std::io::{self, Write};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};

use anyhow::{Context, Result};
use tempfile::TempPath;

/// Foreign runtime used to execute an embedded script.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runtime {
    /// Python via `uv run --script <path>` (supports PEP 723 inline metadata).
    Uv,
    /// TypeScript/JavaScript via `bun run <path>`.
    Bun,
}

impl Runtime {
    fn program(self) -> &'static str {
        match self {
            Runtime::Uv => "uv",
            Runtime::Bun => "bun",
        }
    }

    fn prefix_args(self) -> &'static [&'static str] {
        match self {
            Runtime::Uv => &["run", "--script"],
            Runtime::Bun => &["run"],
        }
    }
}

/// Definition of a script embedded in the binary via `include_str!`.
#[derive(Debug, Clone, Copy)]
pub struct EmbeddedScript {
    /// Runtime that executes the script.
    pub runtime: Runtime,
    /// Embedded source text from `include_str!(...)`.
    pub source: &'static str,
    /// Repo-relative path used directly in debug builds (e.g. `"src/agent/run.py"`).
    pub dev_path: &'static str,
}

impl EmbeddedScript {
    fn file_name(&self) -> &str {
        Path::new(self.dev_path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(self.dev_path)
    }
}

fn write_temp_script(file_name: &str, source: &str) -> Result<TempPath> {
    let mut file = tempfile::Builder::new()
        .prefix("tyw-script-")
        .suffix(&format!("-{file_name}"))
        .tempfile()
        .with_context(|| format!("Failed to create temp script for `{file_name}`"))?;

    file.write_all(source.as_bytes())
        .with_context(|| format!("Failed to write embedded script `{file_name}`"))?;

    Ok(file.into_temp_path())
}

fn resolve_script_path(
    script: &EmbeddedScript,
    use_dev_path: bool,
) -> Result<(PathBuf, Option<TempPath>)> {
    if use_dev_path {
        let candidate = Path::new(env!("CARGO_MANIFEST_DIR")).join(script.dev_path);
        if candidate.is_file() {
            log::debug!("Running dev script directly: {}", candidate.display());
            return Ok((candidate, None));
        }
    }

    let name = script.file_name();
    let temp = write_temp_script(name, script.source)?;
    let path = temp.to_path_buf();
    log::debug!(
        "Materialized embedded script `{name}` to {}",
        path.display()
    );
    Ok((path, Some(temp)))
}

fn build_command(runtime: Runtime, script_path: &Path, args: &[String]) -> Command {
    let mut cmd = Command::new(runtime.program());
    cmd.args(runtime.prefix_args()).arg(script_path).args(args);

    if let Ok(exe) = std::env::current_exe() {
        cmd.env("TYW_BIN", exe);
    }

    cmd
}

fn run_status(script: &EmbeddedScript, args: &[String]) -> Result<ExitStatus> {
    let (script_path, _temp_guard) = resolve_script_path(script, cfg!(debug_assertions))?;
    let mut cmd = build_command(script.runtime, &script_path, args);

    cmd.status().map_err(|err| {
        let name = script.file_name();
        if err.kind() == io::ErrorKind::NotFound {
            anyhow::anyhow!(
                "`{}` is required to run `{name}` but was not found in PATH",
                script.runtime.program()
            )
        } else {
            anyhow::Error::new(err).context(format!(
                "Failed to execute `{}` for script `{name}`",
                script.runtime.program()
            ))
        }
    })
}

/// Run an embedded script, forwarding its exit code (or terminating signal) on failure.
pub fn run(script: &EmbeddedScript, args: &[String]) -> Result<()> {
    let status = run_status(script, args)?;
    if status.success() {
        return Ok(());
    }

    let code = status
        .code()
        .or_else(|| status.signal().map(|s| 128 + s))
        .unwrap_or(1);
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn temp_script_creates_and_cleans_up_on_drop() {
        let path = {
            let tmp = write_temp_script("hello.py", "print('hi')\n").unwrap();
            let p = tmp.to_path_buf();
            assert!(p.is_file());
            assert_eq!(fs::read_to_string(&p).unwrap(), "print('hi')\n");
            p
        };
        assert!(!path.exists());
    }

    #[test]
    fn resolve_uses_temp_when_dev_mode_disabled() {
        let script = EmbeddedScript {
            runtime: Runtime::Uv,
            source: "print(1)\n",
            dev_path: "Cargo.toml",
        };
        let (path, temp) = resolve_script_path(&script, false).unwrap();
        assert!(temp.is_some());
        assert_eq!(fs::read_to_string(&path).unwrap(), "print(1)\n");
    }

    #[test]
    fn resolve_uses_live_path_when_dev_mode_enabled_and_exists() {
        let script = EmbeddedScript {
            runtime: Runtime::Uv,
            source: "print(1)\n",
            dev_path: "Cargo.toml",
        };
        let (path, temp) = resolve_script_path(&script, true).unwrap();
        assert!(temp.is_none());
        assert!(path.ends_with("Cargo.toml"));
    }

    #[test]
    fn build_command_sets_runtime_args_and_env() {
        let args = vec!["--flag".to_string(), "value".to_string()];
        let cmd = build_command(Runtime::Bun, Path::new("/tmp/demo.ts"), &args);

        assert_eq!(cmd.get_program(), "bun");
        let got_args: Vec<_> = cmd.get_args().map(|a| a.to_string_lossy()).collect();
        assert_eq!(got_args, vec!["run", "/tmp/demo.ts", "--flag", "value"]);

        let envs: std::collections::HashMap<_, _> = cmd
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|s| s.to_string_lossy().into_owned()),
                )
            })
            .collect();
        assert!(envs.contains_key("TYW_BIN"));
    }

    #[test]
    fn uv_end_to_end_if_installed() {
        if Command::new("uv").arg("--version").output().is_err() {
            return;
        }
        let script = EmbeddedScript {
            runtime: Runtime::Uv,
            source: "import os, sys\nassert sys.argv[1:] == ['hello', '--flag']\nassert os.environ.get('TYW_BIN')\n",
            dev_path: "nonexistent/smoke.py",
        };
        let args = vec!["hello".to_string(), "--flag".to_string()];
        let status = run_status(&script, &args).unwrap();
        assert!(status.success());
    }
}
