//! `hennery host login <agent>` (redesign 2026-12 §9.1): the agent's own
//! sign-in, run in this terminal with the program the host really uses,
//! which is not on the user's PATH. Hennery reads, sends and stores no
//! password, token or code: the agent's sign-in talks to the user and
//! keeps what it gets where it always does (`~/.claude`, `~/.codex`,
//! `~/.grok`), and the host's sessions find it there.

use anyhow::{Context, Result, bail};
use clap::Args;
use hennery_host::runtime::agents::{self, GROK};
use hennery_host::runtime::install::{InstalledSet, Layout};
use hennery_host::runtime::manifest::{self, Manifest, Platform};
use hennery_host::runtime::programs;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Args)]
pub struct LoginArgs {
    /// The agent to sign in: claude, codex or grok.
    pub agent: String,
    /// The host's data directory, as for `host run`: for `hennery up`, its
    /// `<data-dir>/host`. Else the installed service's host, else the
    /// platform's (distribution spec §8).
    #[arg(long, env = "HENNERY_HOST_DATA_DIR")]
    pub data_dir: Option<PathBuf>,
    /// Passed to the agent's own sign-in after its arguments, e.g.
    /// `-- --device-auth` for Grok on a host without a browser.
    #[arg(last = true)]
    pub args: Vec<String>,
}

/// The program and arguments that sign `agent` in, as the host runs it:
/// the operator's own CLI (`--use-cli`), else the set's bundled one, else,
/// for a program, what is installed under `programs/`.
pub fn sign_in_command(
    data_dir: &Path,
    agent: &str,
    set: Option<&InstalledSet>,
    overrides: &BTreeMap<String, PathBuf>,
    manifest: &Manifest,
    platform: Option<Platform>,
) -> Result<(PathBuf, Vec<String>)> {
    if !manifest::is_agent_name(agent) {
        bail!("{agent:?} is not an agent name");
    }
    let own = overrides.get(agent).map(|path| agents::check_cli(path)).transpose()?;
    // The agent's own sign-in: Claude's `auth login`, the others' `login`.
    let words = || -> Vec<String> {
        match agent {
            "claude" => vec!["auth".into(), "login".into()],
            _ => vec!["login".into()],
        }
    };
    match agent {
        "claude" | "codex" => {
            if let Some(path) = own {
                return Ok((path, words()));
            }
            let set = set.context("no adapter set is installed: run `hennery host adapters update`")?;
            let cli = crate::doctor::agents::bundled_cli(set, agent).with_context(|| {
                format!(
                    "the set has no bundled {agent} CLI (run `hennery host adapters update`, or sign in with your own)"
                )
            })?;
            let mut args: Vec<String> = cli.args.clone();
            args.extend(words());
            Ok((cli.program, args))
        }
        GROK => {
            if let Some(path) = own {
                return Ok((path, words()));
            }
            let layout = Layout::new(data_dir)?;
            let platform = platform.context("this platform has no pinned program")?;
            let installed = match programs::pinned(manifest, agent, platform) {
                Some((program, _)) => programs::installed(&layout, agent, program, platform)?,
                None => None,
            }
            .or(programs::installed_any(&layout, agent)?)
            .context("grok is not installed on this host: turn it on in Settings first")?;
            Ok((installed.program, words()))
        }
        _ => bail!("hennery signs in claude, codex and grok, not {agent:?}"),
    }
}

/// Replace this process with the agent's sign-in, in this terminal.
pub fn run(args: LoginArgs) -> Result<std::process::ExitCode> {
    use std::os::unix::process::CommandExt;
    let data_dir = crate::data_dir::host_or_installed(args.data_dir.clone(), crate::data_dir::HostUse::Login)?;
    let set = Layout::new(&data_dir)
        .ok()
        .and_then(|layout| layout.current().ok().flatten());
    let overrides = agents::cli_overrides(&data_dir).unwrap_or_default();
    let (program, mut argv) = sign_in_command(
        &data_dir,
        &args.agent,
        set.as_ref(),
        &overrides,
        &Manifest::embedded(),
        Platform::current(),
    )?;
    argv.extend(args.args);
    eprintln!(
        "Signing in {} with {}. Hennery reads and stores none of it.",
        args.agent,
        program.display()
    );
    let mut command = std::process::Command::new(&program);
    command.args(&argv);
    // The host's own secrets never reach an agent, and a CLI doctor runs
    // installs nothing (`spawn::agent_env`).
    for var in hennery_host::adapter::NESTING_VARS
        .iter()
        .chain(hennery_host::adapter::HOST_SECRET_VARS)
        .chain(hennery_host::adapter::HOST_LOG_VARS)
    {
        command.env_remove(var);
    }
    command.env("DISABLE_AUTOUPDATER", "1");
    let err = command.exec();
    Err(err).with_context(|| format!("run {}", program.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn executable(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn an_own_cli_signs_in_with_the_agents_own_words() {
        let dir = tempfile::tempdir().unwrap();
        let claude = executable(dir.path(), "claude");
        let codex = executable(dir.path(), "codex");
        let grok = executable(dir.path(), "grok");
        let overrides = BTreeMap::from([
            ("claude".to_string(), claude.clone()),
            ("codex".to_string(), codex.clone()),
            ("grok".to_string(), grok.clone()),
        ]);
        let manifest = Manifest::embedded();
        let at =
            |agent: &str| sign_in_command(dir.path(), agent, None, &overrides, &manifest, Platform::current()).unwrap();
        assert_eq!(at("claude"), (claude, vec!["auth".to_string(), "login".to_string()]));
        assert_eq!(at("codex"), (codex, vec!["login".to_string()]));
        assert_eq!(at("grok"), (grok, vec!["login".to_string()]));
        let err = format!(
            "{:#}",
            sign_in_command(dir.path(), "gemini", None, &overrides, &manifest, Platform::current()).unwrap_err()
        );
        assert!(err.contains("not \"gemini\""), "{err}");
        assert!(sign_in_command(dir.path(), "Bad", None, &overrides, &manifest, Platform::current()).is_err());
    }

    #[test]
    fn without_a_set_or_a_program_the_command_says_what_to_do() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = Manifest::embedded();
        let none = BTreeMap::new();
        let err = format!(
            "{:#}",
            sign_in_command(dir.path(), "claude", None, &none, &manifest, Platform::current()).unwrap_err()
        );
        assert!(err.contains("adapters update"), "{err}");
        let err = format!(
            "{:#}",
            sign_in_command(dir.path(), "grok", None, &none, &manifest, Platform::current()).unwrap_err()
        );
        assert!(err.contains("turn it on in Settings"), "{err}");
        // An installed program, whatever its version, signs in.
        let layout = Layout::new(dir.path()).unwrap();
        let program_dir = layout.programs().join("grok-1.0.100-x-abcd");
        std::fs::create_dir_all(program_dir.join("bin")).unwrap();
        let binary = executable(&program_dir.join("bin"), "grok");
        let record = programs::ProgramRecord {
            layout: programs::LAYOUT,
            agent: "grok".into(),
            version: "1.0.100".into(),
            platform: "x".into(),
            sha256: "ab".repeat(32),
        };
        std::fs::write(
            program_dir.join(programs::RECORD),
            serde_json::to_string(&record).unwrap(),
        )
        .unwrap();
        let (program, args) = sign_in_command(dir.path(), "grok", None, &none, &manifest, Platform::current()).unwrap();
        assert_eq!(program, binary);
        assert_eq!(args, ["login"]);
    }
}
