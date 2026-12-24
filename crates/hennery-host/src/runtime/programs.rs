//! Programs an owner turns on per host (redesign 2026-12 §9.1): native
//! agents outside the pinned set (`manifest.programs`, Grok), downloaded
//! when they are turned on. In the host's data directory:
//!
//! ```text
//! adapters/programs/<agent>-<version>-<platform>-<digest>/  one complete program
//!     hennery-program.json                                  its record
//!     bin/<agent>                                           the program, 0755
//! adapters/programs/.staging-<name>                         one being installed
//! ```
//!
//! A program directory exists only once it is complete (staged, then
//! renamed). The tarball is checked against the digest the manifest pins
//! before anything is extracted, and the decompressed program against its
//! own digest and size before it is run once (`--version`): a failed
//! download, a wrong digest or a program that does not run here leaves the
//! host as it was, its staging directory removed (the download itself is
//! kept and resumes). Older versions of the same agent go at the next host
//! start (`collect_at_start`), never while the host runs: Grok starts
//! itself again from its own path (its sandbox, its leader, its workers),
//! so a version a live session runs must stay in place.

use super::download::{self, Expected, Sources};
use super::extract;
use super::install::{self, Layout, SPACE_MARGIN};
use super::manifest::{self, Manifest, Platform, Program, ProgramFile};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The installer's layout for programs; bumped whenever it changes.
pub const LAYOUT: u32 = 1;

/// The record each program directory keeps of itself.
pub const RECORD: &str = "hennery-program.json";

/// How often a download's progress is read while it runs.
const PROGRESS_EVERY: std::time::Duration = std::time::Duration::from_millis(250);

/// `hennery-program.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgramRecord {
    pub layout: u32,
    pub agent: String,
    pub version: String,
    pub platform: String,
    /// Of the program, as the manifest pinned it.
    pub sha256: String,
}

/// An installed, complete program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledProgram {
    pub agent: String,
    pub version: String,
    /// Its directory, absolute.
    pub path: PathBuf,
    /// The program itself, absolute: what a session starts.
    pub program: PathBuf,
}

/// How far a download is, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub done: u64,
    pub total: u64,
}

/// The pinned program `agent` for `platform`, if the manifest has one.
pub fn pinned<'a>(manifest: &'a Manifest, agent: &str, platform: Platform) -> Option<(&'a Program, &'a ProgramFile)> {
    let program = manifest.programs.get(agent)?;
    let file = program.platforms.get(platform.key())?;
    Some((program, file))
}

/// The directory name of one program: agent, version, platform and the
/// start of its digest, so another pin of the same version is another
/// directory.
pub fn dir_name(agent: &str, version: &str, platform: Platform, sha256: &str) -> String {
    format!(
        "{agent}-{version}-{}-{}",
        platform.key(),
        &sha256[..16.min(sha256.len())]
    )
}

/// `agent` at the pinned version, if it is installed and complete: its
/// record agrees with the pin and its program is a file of the pinned
/// size.
pub fn installed(
    layout: &Layout,
    agent: &str,
    program: &Program,
    platform: Platform,
) -> Result<Option<InstalledProgram>> {
    let Some(file) = program.platforms.get(platform.key()) else {
        return Ok(None);
    };
    let path = layout
        .programs()
        .join(dir_name(agent, &program.version, platform, &file.sha256));
    let record = match std::fs::read_to_string(path.join(RECORD)) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err).with_context(|| format!("read {}", path.join(RECORD).display())),
    };
    let record: ProgramRecord =
        serde_json::from_str(&record).with_context(|| format!("parse {}", path.join(RECORD).display()))?;
    let expected = ProgramRecord {
        layout: LAYOUT,
        agent: agent.to_string(),
        version: program.version.clone(),
        platform: platform.key().to_string(),
        sha256: file.sha256.clone(),
    };
    if record != expected {
        return Ok(None);
    }
    let binary = path.join("bin").join(agent);
    let meta = match std::fs::symlink_metadata(&binary) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err).with_context(|| format!("inspect {}", binary.display())),
    };
    if !meta.is_file() || meta.len() != file.size {
        return Ok(None);
    }
    Ok(Some(InstalledProgram {
        agent: agent.to_string(),
        version: program.version.clone(),
        path,
        program: binary,
    }))
}

/// Install `agent` at the pinned version from `sources`, unless it is
/// installed already; `progress` hears how far the download is. Under the
/// same lock as the set installs: one install at a time.
pub async fn install(
    layout: &Layout,
    agent: &str,
    program: &Program,
    platform: Platform,
    sources: &Sources,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<InstalledProgram> {
    if !manifest::is_agent_name(agent) {
        bail!("{agent:?} is not an agent name");
    }
    let file = program
        .platforms
        .get(platform.key())
        .with_context(|| format!("{agent} has no program for {}", platform.key()))?;
    let log = |line: &str| tracing::info!("{line}");
    let _lock = install::lock_install(layout, &log).await?;
    for dir in [layout.adapters(), layout.downloads(), layout.programs()] {
        crate::identity::create_private_dir(&dir)?;
    }
    if let Some(done) = installed(layout, agent, program, platform)? {
        return Ok(done);
    }
    let needed = file.archive_size + file.unpacked_size + file.size + SPACE_MARGIN;
    let free = install::free_space(&layout.adapters())?;
    if free < needed {
        bail!(
            "installing {agent} needs {} MB free in {}, and {} MB are",
            needed >> 20,
            layout.adapters().display(),
            free >> 20
        );
    }
    let digest = manifest::sri_sha512(&file.integrity)?;
    let part = layout.downloads().join(format!("{}.part", &hex::encode(digest)[..32]));
    let url = sources.locate(&file.url)?;
    let total = file.archive_size;
    progress(Progress {
        done: std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0).min(total),
        total,
    });
    {
        let fetch = download::fetch(&url, &part, total, Expected::Sha512(digest));
        tokio::pin!(fetch);
        let mut tick = tokio::time::interval(PROGRESS_EVERY);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                fetched = &mut fetch => { fetched?; break }
                _ = tick.tick() => {
                    let done = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0).min(total);
                    progress(Progress { done, total });
                }
            }
        }
    }
    progress(Progress { done: total, total });
    let name = dir_name(agent, &program.version, platform, &file.sha256);
    let staging = layout.programs().join(format!(".staging-{name}"));
    if std::fs::symlink_metadata(&staging).is_ok() {
        std::fs::remove_dir_all(&staging)?;
    }
    let staged = stage(layout, agent, program, file, platform, &part, &staging, &name, &log).await;
    if staged.is_err() {
        // Nothing of a failed install stays but the download, which resumes.
        let _ = std::fs::remove_dir_all(&staging);
    }
    let path = staged?;
    let _ = std::fs::remove_file(&part);
    Ok(InstalledProgram {
        agent: agent.to_string(),
        version: program.version.clone(),
        path: path.clone(),
        program: path.join("bin").join(agent),
    })
}

/// Extract, decompress, check and run the program once in `staging`, then
/// publish it as `<programs>/<name>`: the path, once complete.
#[allow(clippy::too_many_arguments)]
async fn stage(
    layout: &Layout,
    agent: &str,
    program: &Program,
    file: &ProgramFile,
    platform: Platform,
    part: &Path,
    staging: &Path,
    name: &str,
    log: &(dyn Fn(&str) + Sync),
) -> Result<PathBuf> {
    std::fs::create_dir(staging)?;
    let package = staging.join("package");
    let max = file.unpacked_size + extract::SIZE_ALLOWANCE;
    let (tgz, dest) = (part.to_path_buf(), package.clone());
    tokio::task::spawn_blocking(move || extract::package(&tgz, &dest, max))
        .await?
        .with_context(|| format!("extract {}", file.url))?;
    let compressed = package.join(&file.compressed);
    if !std::fs::symlink_metadata(&compressed).is_ok_and(|m| m.is_file()) {
        bail!("{}: no {} in the package", file.url, file.compressed);
    }
    std::fs::create_dir(staging.join("bin"))?;
    let binary = staging.join("bin").join(agent);
    let mut sha256 = [0u8; 32];
    hex::decode_to_slice(&file.sha256, &mut sha256).context("the pinned program digest")?;
    let (src, dst, size) = (compressed, binary.clone(), file.size);
    tokio::task::spawn_blocking(move || extract::brotli_program(&src, &dst, size, &sha256)).await??;
    // The package itself is not needed any more: only the program is kept.
    std::fs::remove_dir_all(&package)?;
    // Before anything depends on it: a data directory mounted noexec, or a
    // program built for another machine, fails here, not at a session.
    let output = install::first_run_version(
        &binary,
        install::FIRST_RUN_DEADLINE,
        std::time::Duration::from_secs(10),
        &format!("the downloaded {agent}"),
        log,
    )
    .await?;
    if !output.status.success() {
        bail!("the downloaded {agent} does not run here ({})", output.status);
    }
    let record = ProgramRecord {
        layout: LAYOUT,
        agent: agent.to_string(),
        version: program.version.clone(),
        platform: platform.key().to_string(),
        sha256: file.sha256.clone(),
    };
    install::write_synced(
        &staging.join(RECORD),
        format!("{}\n", serde_json::to_string_pretty(&record)?).as_bytes(),
    )?;
    extract::sync_tree(staging)?;
    extract::barrier(&staging.join(RECORD))?;
    let path = layout.programs().join(name);
    if std::fs::symlink_metadata(&path).is_ok() {
        // Not a complete program of this layout (`installed` said no): replaced.
        std::fs::remove_dir_all(&path)?;
    }
    std::fs::rename(staging, &path).with_context(|| format!("rename {} to {}", staging.display(), path.display()))?;
    extract::sync_dir(&layout.programs())?;
    Ok(path)
}

/// Remove every other directory of `agent` under `programs/`, staging ones
/// included, but `keep`. Only at a host start, when no session runs any of
/// them.
pub fn collect_older(layout: &Layout, agent: &str, keep: Option<&str>) -> Result<()> {
    let prefix = format!("{agent}-");
    let staging = format!(".staging-{agent}-");
    let dir = layout.programs();
    if !dir.is_dir() {
        return Ok(());
    }
    for entry in std::fs::read_dir(&dir)? {
        let path = entry?.path();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string();
        if keep == Some(name.as_str()) || !(name.starts_with(&prefix) || name.starts_with(&staging)) {
            continue;
        }
        std::fs::remove_dir_all(&path).with_context(|| format!("remove {}", path.display()))?;
    }
    Ok(())
}

/// At a host start: every program's older versions and leftover staging
/// directories go; the pinned version, if installed, stays. Where the
/// pinned version is not installed yet, the newest other version stays
/// too: it runs until the pinned one is downloaded.
pub fn collect_at_start(layout: &Layout, manifest: &Manifest, platform: Platform) {
    for (agent, program) in &manifest.programs {
        let keep = match installed(layout, agent, program, platform) {
            Ok(Some(pinned)) => Some(pinned),
            _ => installed_any(layout, agent).ok().flatten(),
        };
        let keep = keep.and_then(|p| p.path.file_name().map(|n| n.to_string_lossy().into_owned()));
        if let Err(err) = collect_older(layout, agent, keep.as_deref()) {
            tracing::warn!("{agent}: older versions were not removed: {err:#}");
        }
    }
}

/// The newest complete version of `agent` under `programs/`, whatever the
/// manifest pins: what runs until the pinned one is downloaded.
pub fn installed_any(layout: &Layout, agent: &str) -> Result<Option<InstalledProgram>> {
    let dir = layout.programs();
    if !dir.is_dir() {
        return Ok(None);
    }
    let prefix = format!("{agent}-");
    let mut found: Option<InstalledProgram> = None;
    for entry in std::fs::read_dir(&dir)? {
        let path = entry?.path();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string();
        if !name.starts_with(&prefix) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(path.join(RECORD)) else {
            continue;
        };
        let Ok(record) = serde_json::from_str::<ProgramRecord>(&text) else {
            continue;
        };
        if record.layout != LAYOUT || record.agent != agent {
            continue;
        }
        let binary = path.join("bin").join(agent);
        if !std::fs::symlink_metadata(&binary).is_ok_and(|m| m.is_file()) {
            continue;
        }
        let candidate = InstalledProgram {
            agent: agent.to_string(),
            version: record.version,
            path: path.clone(),
            program: binary,
        };
        if found
            .as_ref()
            .is_none_or(|f| version_key(&candidate.version) > version_key(&f.version))
        {
            found = Some(candidate);
        }
    }
    Ok(found)
}

/// A version's parts as numbers, for ordering (`1.0.116` after `1.0.99`).
fn version_key(version: &str) -> Vec<u64> {
    version.split('.').map(|p| p.parse().unwrap_or(0)).collect()
}

/// The arguments a program is started with over ACP stdio, from the
/// manifest, after its own.
pub fn command(installed: &InstalledProgram, program: &Program) -> crate::adapter::AgentCommand {
    crate::adapter::AgentCommand {
        program: installed.program.to_string_lossy().into_owned(),
        args: program.args.clone(),
        env: Vec::new(),
    }
}

/// Whether `path` is under `programs/`: a program the host installed.
pub fn is_under_programs(layout: &Layout, path: &Path) -> bool {
    path.starts_with(layout.programs())
}
