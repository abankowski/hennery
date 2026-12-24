//! The host's default agents from its installed set (distribution spec
//! §3.2): `claude` and `codex` as `<runtime>/bin/node <set>/<agent>/<entry>`,
//! by absolute paths, never through `current`; and the operator's own CLIs
//! (`--use-cli`, §13 decision 5), recorded in `host.toml`.

use super::download::Sources;
use super::install::{self, InstalledSet, Layout, Selection};
use super::manifest::{Manifest, Platform};
use super::programs;
use crate::adapter::AgentCommand;
use crate::identity::{CONFIG_FILE, read_table, write_private};
use crate::profile::Profile;
use anyhow::{Context, Result, bail};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};

/// Grok Build speaks ACP directly and has no bundled CLI.
pub const GROK: &str = "grok";

/// `host.toml`'s table of switches (redesign 2026-12 §9.1): `name = true`
/// turns an agent on for this host, `false` off; absent means its default.
pub const AGENTS_TABLE: &str = "agents";

/// Whether `agent` is on where `host.toml` says nothing: the set's agents
/// are, a program (`manifest.programs`) is not.
pub fn default_on(agent: &str) -> bool {
    agent != GROK
}

/// The switches `host.toml` records, by agent.
pub fn switches(data_dir: &Path) -> Result<BTreeMap<String, bool>> {
    let path = data_dir.join(CONFIG_FILE);
    let table = read_table(&path)?;
    let mut out = BTreeMap::new();
    if let Some(agents) = table.get(AGENTS_TABLE) {
        let agents = agents
            .as_table()
            .with_context(|| format!("{}: [{AGENTS_TABLE}] is not a table", path.display()))?;
        for (agent, value) in agents {
            let on = value
                .as_bool()
                .with_context(|| format!("{}: {AGENTS_TABLE}.{agent} is not true or false", path.display()))?;
            out.insert(agent.clone(), on);
        }
    }
    Ok(out)
}

/// Record `agent`'s switch in `host.toml`, keeping every other key. The
/// host must be paired.
pub fn set_switch(data_dir: &Path, agent: &str, on: bool) -> Result<()> {
    if !super::manifest::is_agent_name(agent) {
        bail!("{agent:?} is not an agent name");
    }
    let path = data_dir.join(CONFIG_FILE);
    if !path.exists() {
        bail!(
            "{} does not exist: pair this host first (`hennery host join`)",
            path.display()
        );
    }
    let mut table = read_table(&path)?;
    let agents = table
        .entry(AGENTS_TABLE)
        .or_insert_with(|| toml::Value::Table(toml::Table::new()))
        .as_table_mut()
        .with_context(|| format!("{}: [{AGENTS_TABLE}] is not a table", path.display()))?;
    agents.insert(agent.to_string(), toml::Value::Boolean(on));
    write_private(&path, toml::to_string(&table)?.as_bytes())
}

/// Where one agent of the manifest stands on this host (redesign 2026-12
/// §9.1): what the host reports, on or off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Standing {
    /// Its switch, or its default.
    pub enabled: bool,
    /// Its program is here: launchable once on.
    pub installed: bool,
    /// The version it runs or would run; none for an operator's own CLI.
    pub version: Option<String>,
    /// It runs the operator's `--use-cli` program.
    pub own_cli: bool,
    /// Bytes to download before it can be turned on; none once installed.
    pub download_size: Option<u64>,
    /// Why it cannot be launched although it is on, in the host's words.
    pub note: Option<String>,
}

/// The variable through which each pinned adapter takes another CLI.
pub const CLI_VARS: &[(&str, &str)] = &[("claude", "CLAUDE_CODE_EXECUTABLE"), ("codex", "CODEX_PATH")];

/// `host.toml`'s table of CLI overrides.
pub const CLI_TABLE: &str = "cli";

/// How long a host start spends installing the pinned set before it runs
/// on what it has.
pub const START_INSTALL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15 * 60);

/// What `--use-cli <agent>=bundled` means: back to the pinned CLI.
pub const BUNDLED: &str = "bundled";

fn cli_var(agent: &str) -> Option<&'static str> {
    CLI_VARS.iter().find(|(a, _)| *a == agent).map(|(_, v)| *v)
}

/// One `--use-cli` argument: `agent=/absolute/path`, or reset with `agent=bundled` (`grok=disabled` for Grok).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UseCli {
    pub agent: String,
    /// `None` removes the entry.
    pub path: Option<PathBuf>,
}

impl UseCli {
    pub fn parse(arg: &str) -> Result<Self> {
        let (agent, path) = arg
            .split_once('=')
            .context("expected agent=/path/to/cli or agent=bundled")?;
        if agent != GROK && cli_var(agent).is_none() {
            let known: Vec<&str> = CLI_VARS.iter().map(|(a, _)| *a).chain([GROK]).collect();
            bail!("--use-cli knows the agents {known:?}, not {agent:?}");
        }
        let reset = if agent == GROK { "disabled" } else { BUNDLED };
        let path = if path == reset {
            None
        } else {
            Some(check_cli(Path::new(path))?)
        };
        Ok(Self {
            agent: agent.to_string(),
            path,
        })
    }
}

/// An operator's CLI: an absolute path of plain components (kept as given,
/// not resolved, so a version manager's link keeps working), naming an
/// executable regular file.
pub fn check_cli(path: &Path) -> Result<PathBuf> {
    // `components()` drops a `.` inside a path, so a path that is not its
    // own components joined again had one.
    // (`Path`'s own `==` compares components, so compare the bytes.)
    let plain = path.components().collect::<PathBuf>().as_os_str() == path.as_os_str();
    if !path.is_absolute() || !plain || path.components().any(|c| matches!(c, Component::ParentDir)) {
        bail!("{} is not an absolute path without `.` or `..`", path.display());
    }
    let meta = std::fs::metadata(path).with_context(|| format!("{} cannot be read", path.display()))?;
    if !meta.is_file() || meta.permissions().mode() & 0o111 == 0 {
        bail!("{} is not an executable file", path.display());
    }
    Ok(path.to_path_buf())
}

/// The overrides `host.toml` records, by agent.
pub fn cli_overrides(data_dir: &Path) -> Result<BTreeMap<String, PathBuf>> {
    let path = data_dir.join(CONFIG_FILE);
    let table = read_table(&path)?;
    let mut out = BTreeMap::new();
    if let Some(cli) = table.get(CLI_TABLE) {
        let cli = cli
            .as_table()
            .with_context(|| format!("{}: [{CLI_TABLE}] is not a table", path.display()))?;
        for (agent, value) in cli {
            let value = value
                .as_str()
                .with_context(|| format!("{}: {CLI_TABLE}.{agent} is not a path", path.display()))?;
            out.insert(agent.clone(), PathBuf::from(value));
        }
    }
    Ok(out)
}

/// Record (or, with `path: None`, remove) an override in `host.toml`,
/// keeping every other key. The host must be paired.
pub fn set_cli_override(data_dir: &Path, choice: &UseCli) -> Result<()> {
    let path = data_dir.join(CONFIG_FILE);
    if !path.exists() {
        bail!(
            "{} does not exist: pair this host first (`hennery host join`)",
            path.display()
        );
    }
    let mut table = read_table(&path)?;
    let cli = table
        .entry(CLI_TABLE)
        .or_insert_with(|| toml::Value::Table(toml::Table::new()))
        .as_table_mut()
        .with_context(|| format!("{}: [{CLI_TABLE}] is not a table", path.display()))?;
    match &choice.path {
        Some(cli_path) => {
            let text = cli_path.to_str().context("the CLI's path is not UTF-8")?;
            cli.insert(choice.agent.clone(), toml::Value::String(text.to_string()));
        }
        None => {
            cli.remove(&choice.agent);
        }
    }
    if cli.is_empty() {
        table.remove(CLI_TABLE);
    }
    write_private(&path, toml::to_string(&table)?.as_bytes())
}

/// The agents whose bundled CLI an install leaves out.
pub fn skipped(overrides: &BTreeMap<String, PathBuf>) -> BTreeSet<String> {
    // A hand-written key for an agent with no CLI variable skips nothing:
    // it would otherwise make every pinned selection fail.
    overrides
        .keys()
        .filter(|agent| cli_var(agent).is_some())
        .cloned()
        .collect()
}

/// The agents a set launches, and what kept any from it.
#[derive(Debug, Default)]
pub struct Agents {
    pub agents: HashMap<String, AgentCommand>,
    /// Each launched agent's profile (`Profile::of_installed`): an agent
    /// with its `--use-cli` CLI is not the pinned one any more.
    pub profiles: HashMap<String, Profile>,
    /// The Codex CLI a forget runs `app-server` from (plan 9d decision 9):
    /// `<node> <set>/codex/<the pinned launcher>` when the set has it, or
    /// `--use-cli codex=…`'s binary. Its version is checked when it runs.
    pub codex_app_server: Option<AgentCommand>,
    /// Every agent the manifest knows, and the operator's own Grok, on or
    /// off (redesign 2026-12 §9.1).
    pub standings: BTreeMap<String, Standing>,
    /// One line per agent left out, or launched with a caveat.
    pub notes: Vec<String>,
}

impl Agents {
    /// Include standalone CLIs even when the pinned set is unavailable.
    pub fn add_standalone(&mut self, overrides: &BTreeMap<String, PathBuf>) {
        let Some(path) = overrides.get(GROK) else { return };
        match check_cli(path) {
            Ok(path) => {
                self.agents.insert(
                    GROK.into(),
                    AgentCommand {
                        program: path.to_string_lossy().into_owned(),
                        // Keep the process local to this session even if the user's
                        // interactive CLI is configured to share a leader.
                        args: vec!["agent".into(), "--no-leader".into(), "stdio".into()],
                        env: Vec::new(),
                    },
                );
                self.profiles.insert(GROK.into(), Profile::Generic);
                self.standings.insert(
                    GROK.into(),
                    Standing {
                        enabled: true,
                        installed: true,
                        version: None,
                        own_cli: true,
                        download_size: None,
                        note: None,
                    },
                );
            }
            Err(err) => {
                let why = format!("grok is unavailable: {err:#}");
                self.standings.insert(
                    GROK.into(),
                    Standing {
                        enabled: true,
                        installed: false,
                        version: None,
                        own_cli: true,
                        download_size: None,
                        note: Some(why.clone()),
                    },
                );
                self.notes.push(why);
            }
        }
    }

    /// Apply `host.toml`'s switches: an agent switched off is not launched
    /// but keeps its standing; every agent of the set gets one.
    pub fn apply_switches(&mut self, set: Option<&InstalledSet>, switches: &BTreeMap<String, bool>) {
        if let Some(set) = set {
            for (name, adapter) in &set.record.adapters {
                let launched = self.agents.contains_key(name);
                self.standings.entry(name.clone()).or_insert_with(|| Standing {
                    enabled: true,
                    installed: launched,
                    version: Some(adapter.version.clone()),
                    own_cli: adapter.cli_skipped,
                    download_size: None,
                    note: (!launched).then(|| format!("{name} is not launchable from the set")),
                });
            }
        }
        for (name, standing) in &mut self.standings {
            let on = switches.get(name).copied().unwrap_or(standing.enabled);
            standing.enabled = on;
            if !on {
                self.agents.remove(name);
                self.profiles.remove(name);
            }
        }
    }

    /// Add the manifest's programs (redesign 2026-12 §9.1): one switched on
    /// and installed is launched with the manifest's arguments; one
    /// switched on but missing is a standing with a note; one off, or one
    /// the operator replaced with `--use-cli`, is only a standing.
    pub fn add_programs(
        &mut self,
        layout: Option<&Layout>,
        manifest: &Manifest,
        platform: Option<Platform>,
        switches: &BTreeMap<String, bool>,
    ) {
        for (name, program) in &manifest.programs {
            if self.standings.get(name).is_some_and(|s| s.own_cli) {
                continue;
            }
            let Some(platform) = platform else {
                self.standings.insert(
                    name.clone(),
                    Standing {
                        enabled: false,
                        installed: false,
                        version: Some(program.version.clone()),
                        own_cli: false,
                        download_size: None,
                        note: Some(format!("{name} has no program for this platform")),
                    },
                );
                continue;
            };
            let Some(file) = program.platforms.get(platform.key()) else {
                continue;
            };
            let enabled = switches.get(name).copied().unwrap_or(default_on(name));
            let installed = match layout.map(|layout| programs::installed(layout, name, program, platform)) {
                Some(Ok(installed)) => installed,
                Some(Err(err)) => {
                    self.notes
                        .push(format!("{name}: its program could not be read: {err:#}"));
                    None
                }
                None => None,
            };
            let mut note = None;
            let mut version = Some(program.version.clone());
            match (&installed, enabled) {
                (Some(installed), true) => {
                    self.agents.insert(name.clone(), programs::command(installed, program));
                    self.profiles.insert(name.clone(), Profile::Generic);
                }
                (None, true) => {
                    // The pinned version is not here yet (a Hennery update
                    // pinned a newer one): the newest installed version
                    // runs until it is downloaded, which the roster starts.
                    let older = layout.and_then(|layout| programs::installed_any(layout, name).ok().flatten());
                    match older {
                        Some(older) => {
                            let why = format!(
                                "{name} runs {} until the pinned {} is downloaded",
                                older.version, program.version
                            );
                            self.notes.push(why.clone());
                            note = Some(why);
                            version = Some(older.version.clone());
                            self.agents.insert(name.clone(), programs::command(&older, program));
                            self.profiles.insert(name.clone(), Profile::Generic);
                        }
                        None => {
                            let why = format!("{name} is turned on, but its program is not installed yet");
                            self.notes.push(why.clone());
                            note = Some(why);
                        }
                    }
                }
                (_, false) => {}
            }
            self.standings.insert(
                name.clone(),
                Standing {
                    enabled,
                    installed: installed.is_some(),
                    version,
                    own_cli: false,
                    download_size: installed.is_none().then_some(file.archive_size),
                    note,
                },
            );
        }
    }
}

/// Each adapter of `set`, started as `<node> <set>/<agent>/<entry>`, with
/// the override's variable when `host.toml` has one (checked again now).
/// A set without an agent's bundled CLI launches that agent only with an
/// override (A6).
pub fn from_set(set: &InstalledSet, overrides: &BTreeMap<String, PathBuf>) -> Agents {
    let mut out = Agents::default();
    for (name, adapter) in &set.record.adapters {
        let entry = set.path.join(name).join(&adapter.entry);
        let mut command = AgentCommand {
            program: set.node.to_string_lossy().into_owned(),
            args: vec![entry.to_string_lossy().into_owned()],
            env: Vec::new(),
        };
        let mut own_cli = false;
        match (overrides.get(name), cli_var(name)) {
            (Some(path), Some(var)) => match check_cli(path) {
                Ok(path) => {
                    own_cli = true;
                    if name == crate::agent_home::CODEX {
                        out.codex_app_server = Some(AgentCommand {
                            program: path.to_string_lossy().into_owned(),
                            args: Vec::new(),
                            env: Vec::new(),
                        });
                    }
                    command.env.push((var.to_string(), path.to_string_lossy().into_owned()));
                    if !adapter.cli_skipped {
                        out.notes.push(format!(
                            "{name}: using {} rather than the set's bundled CLI",
                            path.display()
                        ));
                    }
                }
                Err(err) => {
                    out.notes
                        .push(format!("{name} is unavailable: its --use-cli CLI: {err:#}"));
                    continue;
                }
            },
            (Some(_), None) => {
                out.notes
                    .push(format!("{name}: no CLI override is possible; host.toml's is ignored"));
                if adapter.cli_skipped {
                    continue;
                }
            }
            (None, _) if adapter.cli_skipped => {
                out.notes.push(format!(
                    "{name} is unavailable: its set has no bundled CLI and host.toml names none; \
                     run `hennery host adapters update`"
                ));
                continue;
            }
            (None, _) => {
                if name == crate::agent_home::CODEX {
                    out.codex_app_server = bundled_codex(set);
                }
            }
        }
        out.profiles.insert(name.clone(), Profile::of_installed(name, own_cli));
        out.agents.insert(name.clone(), command);
    }
    out
}

/// The set's bundled Codex launcher, as the embedded manifest pins it
/// (`codex_app_server.bin`), run by the set's Node: if the set has it.
fn bundled_codex(set: &InstalledSet) -> Option<AgentCommand> {
    let pin = super::manifest::Manifest::embedded().codex_app_server?;
    let launcher = set.path.join(crate::agent_home::CODEX).join(&pin.bin);
    launcher.is_file().then(|| AgentCommand {
        program: set.node.to_string_lossy().into_owned(),
        args: vec![launcher.to_string_lossy().into_owned()],
        env: Vec::new(),
    })
}

/// What `prepare` leaves the host with.
#[derive(Debug, Default)]
pub struct Prepared {
    pub agents: Agents,
    /// The set the agents launch from, held for the host's lifetime so no
    /// collection removes it.
    pub in_use: Option<std::fs::File>,
    pub set: Option<InstalledSet>,
}

/// `host run` without `--agent` (decisions 11–13): install `selection` from
/// `sources` if it is not current (unless a rollback holds the host, or
/// there are no valid sources), then take the agents from the current set.
/// Never fails: a host offline at start keeps the set it has, and one with
/// none can still run standalone agents.
pub async fn prepare(
    data_dir: &Path,
    selection: Option<&Selection>,
    sources: Option<&Sources>,
    progress: &(dyn Fn(&str) + Sync),
) -> Prepared {
    let mut notes = Vec::new();
    let overrides = cli_overrides(data_dir).unwrap_or_else(|err| {
        notes.push(format!("host.toml's CLI overrides are ignored: {err:#}"));
        BTreeMap::new()
    });
    let mut prepared = prepare_set(data_dir, selection, sources, progress, &overrides, notes).await;
    prepared.agents.add_standalone(&overrides);
    let manifest = Manifest::embedded();
    // No session runs yet: older versions of the programs can go.
    if let (Ok(layout), Some(platform)) = (Layout::new(data_dir), Platform::current()) {
        programs::collect_at_start(&layout, &manifest, platform);
    }
    finish(data_dir, &mut prepared, &manifest);
    prepared
}

/// What every assembly of the agents ends with: the switches of
/// `host.toml` and `manifest`'s programs (redesign 2026-12 §9.1).
pub fn finish(data_dir: &Path, prepared: &mut Prepared, manifest: &Manifest) {
    let switches = switches(data_dir).unwrap_or_else(|err| {
        prepared
            .agents
            .notes
            .push(format!("host.toml's agent switches are ignored: {err:#}"));
        BTreeMap::new()
    });
    prepared.agents.apply_switches(prepared.set.as_ref(), &switches);
    let layout = Layout::new(data_dir).ok();
    prepared
        .agents
        .add_programs(layout.as_ref(), manifest, Platform::current(), &switches);
}

/// The agents again, from the set a host runs and what `host.toml` and
/// `programs/` hold now: what a switch changes without a restart.
pub fn assemble(data_dir: &Path, set: Option<&InstalledSet>, manifest: &Manifest) -> Agents {
    let mut notes = Vec::new();
    let overrides = cli_overrides(data_dir).unwrap_or_else(|err| {
        notes.push(format!("host.toml's CLI overrides are ignored: {err:#}"));
        BTreeMap::new()
    });
    let mut agents = match set {
        Some(set) if set.node.is_file() => from_set(set, &overrides),
        Some(set) => {
            notes.push(format!("the adapter set's Node ({}) is missing", set.node.display()));
            Agents::default()
        }
        None => Agents::default(),
    };
    notes.append(&mut agents.notes);
    agents.notes = notes;
    agents.add_standalone(&overrides);
    let mut prepared = Prepared {
        agents,
        in_use: None,
        set: set.cloned(),
    };
    finish(data_dir, &mut prepared, manifest);
    prepared.agents
}

async fn prepare_set(
    data_dir: &Path,
    selection: Option<&Selection>,
    sources: Option<&Sources>,
    progress: &(dyn Fn(&str) + Sync),
    overrides: &BTreeMap<String, PathBuf>,
    mut notes: Vec<String>,
) -> Prepared {
    let layout = match Layout::new(data_dir) {
        Ok(layout) => layout,
        Err(err) => {
            notes.push(format!("no managed agents: {err:#}"));
            return Prepared {
                agents: Agents {
                    notes,
                    ..Agents::default()
                },
                ..Prepared::default()
            };
        }
    };
    let current = layout.current().ok().flatten();
    match selection {
        None => notes.push("this platform has no pinned adapter set".into()),
        Some(selection) if current.as_ref().is_some_and(|c| c.id == selection.set_id() && c.node.is_file()) => {}
        Some(_) if layout.held() => notes.push(
            "a rollback holds this host on its adapter set; `hennery host adapters update` returns it to the pinned one"
                .into(),
        ),
        Some(_) if sources.is_none() => notes.push("the pinned adapter set was not installed: no valid mirror".into()),
        Some(selection) => {
            let sources = sources.expect("checked above");
            // Bounded: a start never waits on another install (only out a
            // lock a fork still shares, `LOCK_GRACE`), nor on a
            // download that trickles; what was fetched resumes next time.
            let attempt = install::try_install(&layout, selection, sources, progress);
            match tokio::time::timeout(START_INSTALL_TIMEOUT, attempt).await {
                Ok(Ok(Some(_))) => {}
                Ok(Ok(None)) => notes.push(
                    "the pinned adapter set was not installed: another install of it is running".into(),
                ),
                Ok(Err(err)) => notes.push(format!("the pinned adapter set was not installed: {err:#}")),
                Err(_) => notes.push(format!(
                    "the pinned adapter set was not installed within {} minutes; it resumes at the next start",
                    START_INSTALL_TIMEOUT.as_secs() / 60
                )),
            }
        }
    }
    // Read again: the install may have switched it, or a collection run by
    // `adapters update` meanwhile may have removed what was read.
    let mut lost = None;
    for _ in 0..2 {
        let set = match layout.current() {
            Ok(Some(set)) => set,
            Ok(None) => {
                notes.push("no adapter set is installed: run `hennery host adapters update`".into());
                break;
            }
            Err(err) => {
                notes.push(format!("the current adapter set is unreadable: {err:#}"));
                break;
            }
        };
        let in_use = match install::hold_in_use(&layout, &set) {
            Ok(in_use) => in_use,
            Err(err) => {
                lost = Some(err);
                continue;
            }
        };
        if let Some(selection) = selection
            && set.id != selection.set_id()
        {
            notes.push(format!(
                "running adapter set {}, not the pinned {}",
                set.id,
                selection.set_id()
            ));
        }
        if !set.node.is_file() {
            notes.push(format!(
                "the adapter set's Node ({}) is missing: no bundled adapters run; `hennery host adapters update` installs it again",
                set.node.display()
            ));
            return Prepared {
                agents: Agents {
                    notes,
                    ..Agents::default()
                },
                in_use: Some(in_use),
                set: Some(set),
            };
        }
        let mut agents = from_set(&set, overrides);
        notes.append(&mut agents.notes);
        agents.notes = notes;
        return Prepared {
            agents,
            in_use: Some(in_use),
            set: Some(set),
        };
    }
    if let Some(err) = lost {
        notes.push(format!(
            "the current adapter set went away as the host started: {err:#}"
        ));
    }
    Prepared {
        agents: Agents {
            notes,
            ..Agents::default()
        },
        ..Prepared::default()
    }
}

/// `prepare` for the set this binary pins, less the CLIs `host.toml`
/// overrides.
pub async fn prepare_pinned(data_dir: &Path, sources: Option<&Sources>, progress: &(dyn Fn(&str) + Sync)) -> Prepared {
    let skip = cli_overrides(data_dir).map(|o| skipped(&o)).unwrap_or_default();
    let (selection, why) = match Selection::pinned(&skip) {
        Ok(selection) => (Some(selection), None),
        Err(err) => (None, Some(format!("{err:#}"))),
    };
    let mut prepared = prepare(data_dir, selection.as_ref(), sources, progress).await;
    if let Some(why) = why {
        prepared.agents.notes.insert(0, format!("no pinned adapter set: {why}"));
    }
    prepared
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn grok_runs_without_a_set_and_can_be_disabled() {
        let dir = tempfile::tempdir().unwrap();
        write_private(&dir.path().join(CONFIG_FILE), b"").unwrap();
        assert!(UseCli::parse("grok=bundled").is_err());
        assert!(UseCli::parse("grok=relative").is_err());
        let choice = UseCli::parse("grok=/bin/sh").unwrap();
        set_cli_override(dir.path(), &choice).unwrap();
        assert!(skipped(&cli_overrides(dir.path()).unwrap()).is_empty());
        let started = prepare(dir.path(), None, None, &|_| {}).await.agents;
        assert_eq!(started.agents[GROK].program, "/bin/sh");
        assert_eq!(started.agents[GROK].args, ["agent", "--no-leader", "stdio"]);
        assert_eq!(started.profiles[GROK], Profile::Generic);
        set_cli_override(dir.path(), &UseCli::parse("grok=disabled").unwrap()).unwrap();
        assert!(prepare(dir.path(), None, None, &|_| {}).await.agents.agents.is_empty());
    }

    #[tokio::test]
    #[ignore = "requires a local Grok Build installation and login"]
    async fn grok_live_catalog() {
        let path = PathBuf::from(std::env::var_os("GROK_BIN").expect("set GROK_BIN to the Grok executable"));
        let mut agents = Agents::default();
        agents.add_standalone(&BTreeMap::from([(GROK.into(), path)]));
        let dir = tempfile::tempdir().unwrap();
        let catalog = crate::session::probe_catalog(
            &agents.agents[GROK],
            dir.path().to_owned(),
            agents.profiles[GROK],
            std::time::Duration::from_secs(30),
        )
        .await
        .expect("Grok session/new");
        assert!(catalog.current_model.is_some());
    }

    #[test]
    fn use_cli_takes_an_absolute_executable_or_bundled() {
        assert_eq!(
            UseCli::parse("claude=/bin/sh").unwrap(),
            UseCli {
                agent: "claude".into(),
                path: Some("/bin/sh".into())
            }
        );
        assert_eq!(UseCli::parse("codex=bundled").unwrap().path, None);
        for bad in [
            "claude",
            "gemini=/bin/sh",
            "claude=bin/sh",
            "claude=/bin/../bin/sh",
            "claude=/nonexistent/claude",
            "claude=/etc/hosts",
            "claude=/bin",
            "claude=/bin/./sh",
        ] {
            assert!(UseCli::parse(bad).is_err(), "{bad}");
        }
        // Refused for being relative, whatever the working directory holds.
        let err = format!("{:#}", UseCli::parse("claude=bin/sh").unwrap_err());
        assert!(err.contains("not an absolute path"), "{err}");
        // An override for an agent with no CLI variable skips nothing.
        let overrides = BTreeMap::from([
            ("gemini".to_string(), PathBuf::from("/bin/sh")),
            ("codex".to_string(), PathBuf::from("/bin/sh")),
        ]);
        assert_eq!(skipped(&overrides), BTreeSet::from(["codex".to_string()]));
    }

    #[test]
    fn an_override_is_recorded_and_cleared_keeping_the_pairing() {
        let dir = tempfile::tempdir().unwrap();
        let use_cli = UseCli::parse("claude=/bin/sh").unwrap();
        assert!(set_cli_override(dir.path(), &use_cli).is_err(), "unpaired");
        let key = crate::identity::HostKey::from_seed([1; 32]);
        crate::identity::write_config_to(
            &dir.path().join(CONFIG_FILE),
            "ws://localhost/api/hosts/ws",
            "host-1",
            &key,
        )
        .unwrap();
        set_cli_override(dir.path(), &use_cli).unwrap();
        assert_eq!(cli_overrides(dir.path()).unwrap()["claude"], Path::new("/bin/sh"));
        let paired = read_table(&dir.path().join(CONFIG_FILE)).unwrap();
        assert_eq!(paired["host_id"].as_str(), Some("host-1"));
        set_cli_override(dir.path(), &UseCli::parse("claude=bundled").unwrap()).unwrap();
        assert!(cli_overrides(dir.path()).unwrap().is_empty());
        let text = std::fs::read_to_string(dir.path().join(CONFIG_FILE)).unwrap();
        assert!(!text.contains("[cli]"), "{text}");
        // The pairing still loads with a `[cli]` beside it.
        set_cli_override(dir.path(), &use_cli).unwrap();
        crate::identity::HostKey::from_seed([1; 32])
            .save(&dir.path().join(crate::identity::KEY_FILE))
            .unwrap();
        let paired = crate::identity::Paired::load(dir.path()).unwrap().unwrap();
        assert_eq!(paired.host_id, "host-1");
    }
}
