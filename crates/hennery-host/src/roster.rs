//! The host's agents while it runs (redesign 2026-12 §9.1): what
//! `host run` assembled at start, replaced whenever the owner turns an
//! agent on or off, with no restart and no effect on running sessions.
//! Every reader (a start, a probe, a forget, the `hello`) takes the
//! current list; the collector hears of every change on a connection
//! where it asked (`list_agents`, `set_agent`), as one `agents` frame.

use crate::adapter::AgentCommand;
use crate::profile::Profile;
use crate::runtime::agents::{self, Agents, Standing};
use crate::runtime::download::Sources;
use crate::runtime::install::{InstalledSet, Layout};
use crate::runtime::manifest::{self, Manifest, Platform};
use crate::runtime::programs::{self, Progress};
use crate::uplink::Uplink;
use anyhow::{Result, bail};
use hennery_proto::delegation_host::RuntimeProfile;
use hennery_proto::frames::{AgentAuth, AgentIsolation, AgentProgress, AgentReport, AgentState, HostFrame};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Why a switch was refused: the `error` code the collector gets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub code: &'static str,
    pub message: String,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Refused {}

/// What a managed roster is assembled from again on every change.
pub struct Managed {
    pub data_dir: PathBuf,
    /// The set the host runs; `None` when none is installed.
    pub set: Option<InstalledSet>,
    /// Where a program is downloaded from; `None` with no valid mirror.
    pub sources: Option<Sources>,
    /// The manifest the switches read: the embedded one, or a test's.
    pub manifest: Manifest,
}

/// A download under way, or how the last one ended.
#[derive(Debug, Clone)]
enum Switching {
    /// `pending`: what the owner last asked while it ran (`Some(false)`:
    /// turned off meanwhile, so the program lands switched off).
    Downloading {
        progress: Progress,
        pending: Option<bool>,
    },
    Failed(String),
}

#[derive(Default)]
struct State {
    agents: Agents,
    /// What the last probe or session said of each agent's sign-in.
    auth: BTreeMap<String, AgentAuth>,
    switching: BTreeMap<String, Switching>,
}

/// What a host does once a program is installed and on: a sign-in check
/// with the agent's command and profile (the same probe as "Check again").
pub type Installed = Arc<dyn Fn(String, AgentCommand, Profile) + Send + Sync>;

/// The live roster: cheap to clone, one shared state.
#[derive(Clone)]
pub struct Roster {
    state: Arc<Mutex<State>>,
    managed: Option<Arc<Managed>>,
    /// Run once a program lands switched on (redesign 2026-12 §9.1): the
    /// host checks the sign-in itself, so the row says "Sign in" or
    /// "Ready" rather than "not checked".
    installed: Arc<Mutex<Option<Installed>>>,
    /// Where `agents` frames go, once the host runs.
    uplink: Arc<Mutex<Option<Uplink>>>,
    /// The collector of this connection asked for the agents: it gets
    /// every change until the connection ends.
    wanted: Arc<AtomicBool>,
}

impl Default for Roster {
    fn default() -> Self {
        Self::fixed(HashMap::new(), HashMap::new(), None)
    }
}

impl std::fmt::Debug for Roster {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Roster")
            .field("agents", &self.names())
            .field("fixed", &self.is_fixed())
            .finish()
    }
}

impl Roster {
    /// A fixed list: `--agent` commands, or a test's. Nothing switches it.
    pub fn fixed(
        agents: HashMap<String, AgentCommand>,
        profiles: HashMap<String, Profile>,
        codex_app_server: Option<AgentCommand>,
    ) -> Self {
        let standings = agents
            .keys()
            .map(|name| {
                (
                    name.clone(),
                    Standing {
                        enabled: true,
                        installed: true,
                        version: None,
                        own_cli: false,
                        download_size: None,
                        note: None,
                    },
                )
            })
            .collect();
        Self::new(
            Agents {
                agents,
                profiles,
                codex_app_server,
                standings,
                notes: Vec::new(),
            },
            None,
        )
    }

    /// What `host run` prepared from the installed set, switched by the
    /// owner from now on.
    pub fn managed(agents: Agents, managed: Managed) -> Self {
        Self::new(agents, Some(Arc::new(managed)))
    }

    fn new(agents: Agents, managed: Option<Arc<Managed>>) -> Self {
        Self {
            state: Arc::new(Mutex::new(State {
                agents,
                ..State::default()
            })),
            managed,
            installed: Arc::default(),
            uplink: Arc::default(),
            wanted: Arc::default(),
        }
    }

    /// What to run once a program lands switched on: a sign-in check.
    pub fn on_installed(&self, hook: Installed) {
        *self.installed.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(hook);
    }

    /// Add an agent to a fixed list (a `--agent` command, a test's). A
    /// managed roster takes its agents from the set and the switches, so
    /// one added here lasts until its next reload.
    pub fn add(&self, agent: String, command: AgentCommand) {
        let mut state = self.lock();
        state.agents.standings.insert(
            agent.clone(),
            Standing {
                enabled: true,
                installed: true,
                version: None,
                own_cli: false,
                download_size: None,
                note: None,
            },
        );
        state.agents.agents.insert(agent, command);
    }

    /// The profile of an agent of a fixed list.
    pub fn set_profile(&self, agent: String, profile: Profile) {
        self.lock().agents.profiles.insert(agent, profile);
    }

    /// The Codex CLI a forget runs `app-server` from, for a fixed list.
    pub fn set_codex_app_server(&self, command: Option<AgentCommand>) {
        self.lock().agents.codex_app_server = command;
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn is_fixed(&self) -> bool {
        self.managed.is_none()
    }

    /// How `agent` is started, if it is on and launchable.
    pub fn command(&self, agent: &str) -> Option<AgentCommand> {
        self.lock().agents.agents.get(agent).cloned()
    }

    /// Every launchable agent's command.
    pub fn commands(&self) -> HashMap<String, AgentCommand> {
        self.lock().agents.agents.clone()
    }

    /// The profile of `agent` (`Generic` unless listed).
    pub fn profile(&self, agent: &str) -> Profile {
        self.lock().agents.profiles.get(agent).copied().unwrap_or_default()
    }

    pub fn codex_app_server(&self) -> Option<AgentCommand> {
        self.lock().agents.codex_app_server.clone()
    }

    /// The launchable agents, sorted.
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.lock().agents.agents.keys().cloned().collect();
        names.sort();
        names
    }

    /// Whether `agent` is known here but switched off: a start of it is
    /// refused as `agent_off`, not `unknown_agent`.
    pub fn is_off(&self, agent: &str) -> bool {
        let state = self.lock();
        state.agents.standings.get(agent).is_some_and(|s| !s.enabled) && !state.agents.agents.contains_key(agent)
    }

    /// `hello.mcp_isolation`: every launchable agent, isolated or not.
    pub fn mcp_isolation(&self) -> AgentIsolation {
        let state = self.lock();
        AgentIsolation(
            state
                .agents
                .agents
                .keys()
                .map(|agent| {
                    (
                        agent.clone(),
                        state
                            .agents
                            .profiles
                            .get(agent)
                            .copied()
                            .unwrap_or_default()
                            .mcp_isolation(),
                    )
                })
                .collect(),
        )
    }

    /// `hello.runtime_profiles`.
    pub fn runtime_profiles(&self) -> BTreeMap<String, RuntimeProfile> {
        let state = self.lock();
        state
            .agents
            .agents
            .keys()
            .map(|agent| {
                (
                    agent.clone(),
                    state
                        .agents
                        .profiles
                        .get(agent)
                        .copied()
                        .unwrap_or_default()
                        .runtime_profile(),
                )
            })
            .collect()
    }

    /// The notes `host run` logs: what kept an agent out.
    pub fn notes(&self) -> Vec<String> {
        self.lock().agents.notes.clone()
    }

    /// Where every agent stands, for `agents`.
    pub fn report(&self) -> Vec<AgentReport> {
        let state = self.lock();
        state
            .agents
            .standings
            .iter()
            .map(|(name, standing)| {
                let launched = state.agents.agents.contains_key(name);
                let profile = state.agents.profiles.get(name).copied().unwrap_or_default();
                // A download under way is reported with the switch it lands
                // with (turned off meanwhile: off), and what runs meanwhile
                // (`standing.note`: the installed version, if any).
                let (enabled, agent_state, progress, note) = match state.switching.get(name) {
                    Some(Switching::Downloading { progress, pending }) => (
                        pending.unwrap_or(true),
                        AgentState::Downloading,
                        Some(AgentProgress {
                            done: progress.done,
                            total: progress.total,
                        }),
                        standing.note.clone(),
                    ),
                    Some(Switching::Failed(why)) => (standing.enabled, AgentState::Failed, None, Some(why.clone())),
                    None if !standing.enabled => (false, AgentState::Off, None, None),
                    None if launched => (true, AgentState::Ready, None, None),
                    None => (true, AgentState::Failed, None, standing.note.clone()),
                };
                AgentReport {
                    agent: name.clone(),
                    enabled,
                    state: agent_state,
                    launchable: launched,
                    progress,
                    version: standing.version.clone(),
                    download_size: standing.download_size,
                    auth: state.auth.get(name).copied().unwrap_or(AgentAuth::Unknown),
                    own_cli: standing.own_cli,
                    mcp_isolation: profile.mcp_isolation(),
                    runtime_profile: profile.runtime_profile(),
                    note,
                }
            })
            .collect()
    }

    /// The `agents` frame answering `request_id`, or an unasked one.
    pub fn frame(&self, request_id: Option<String>) -> HostFrame {
        HostFrame::Agents {
            request_id,
            fixed: self.is_fixed(),
            agents: self.report(),
        }
    }

    /// The host runs: `agents` frames go through `uplink`.
    pub fn attach(&self, uplink: Uplink) {
        *self.uplink.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(uplink);
    }

    /// A new collector connection: nothing is sent until it asks.
    pub fn new_connection(&self) {
        self.wanted.store(false, Ordering::SeqCst);
    }

    /// The collector of this connection asked: it hears of every change.
    pub fn asked(&self) {
        self.wanted.store(true, Ordering::SeqCst);
    }

    /// Tell the collector, if it asked on this connection.
    fn changed(&self) {
        if !self.wanted.load(Ordering::SeqCst) {
            return;
        }
        let uplink = self
            .uplink
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(uplink) = uplink {
            uplink.reply(self.frame(None));
        }
    }

    /// What a probe or a session start said of `agent`'s sign-in.
    pub fn auth_seen(&self, agent: &str, auth: AgentAuth) {
        let changed = {
            let mut state = self.lock();
            state.auth.insert(agent.to_string(), auth) != Some(auth)
        };
        if changed {
            self.changed();
        }
    }

    /// The agents again from the set, `host.toml` and `programs/`.
    fn reload(&self, managed: &Managed) {
        let agents = agents::assemble(&managed.data_dir, managed.set.as_ref(), &managed.manifest);
        for note in &agents.notes {
            tracing::info!("{note}");
        }
        self.lock().agents = agents;
    }

    /// Turn `agent` on or off (redesign 2026-12 §9.1). A program not yet
    /// installed is downloaded first, in the background: the switch is
    /// recorded only once it is complete, and `agents` frames follow its
    /// progress. Refused for a fixed list or a name the manifest does not
    /// pin; `host.toml` is the only thing that changes at once.
    pub fn switch(&self, agent: &str, enabled: bool) -> std::result::Result<(), Refused> {
        let Some(managed) = self.managed.clone() else {
            return Err(Refused {
                code: "fixed_agents",
                message: "this host was started with --agent commands: its agents are fixed".into(),
            });
        };
        let manifest = &managed.manifest;
        let known = manifest::is_agent_name(agent)
            && (manifest.adapters.contains_key(agent)
                || manifest.programs.contains_key(agent)
                || self.lock().agents.standings.get(agent).is_some_and(|s| s.own_cli));
        if !known {
            return Err(Refused {
                code: "unknown_agent",
                message: format!("{agent} is not an agent this host's Hennery pins"),
            });
        }
        let (installed, downloading) = {
            let mut state = self.lock();
            let launchable = state.agents.agents.contains_key(agent);
            let mut downloading = false;
            if let Some(Switching::Downloading { pending, .. }) = state.switching.get_mut(agent) {
                *pending = Some(enabled);
                downloading = true;
                // A first download: the switch is taken once it lands. An
                // installed version being upgraded runs meanwhile, so its
                // switch is recorded now, below.
                if !launchable {
                    return Ok(());
                }
            }
            (
                state.agents.standings.get(agent).is_some_and(|s| s.installed),
                downloading,
            )
        };
        if enabled && !installed && !downloading {
            let Some((program, _)) = Platform::current().and_then(|p| programs::pinned(manifest, agent, p)) else {
                // A set adapter can only be missing with its set.
                let message = if manifest.adapters.contains_key(agent) {
                    format!(
                        "{agent} comes with the adapter set, which is not installed on this host: run `hennery host adapters update` there"
                    )
                } else {
                    format!("{agent} has no program for this platform")
                };
                return Err(Refused {
                    code: "switch_failed",
                    message,
                });
            };
            let Some(sources) = managed.sources.clone() else {
                return Err(Refused {
                    code: "switch_failed",
                    message: "this host has no valid source to download from".into(),
                });
            };
            let program = program.clone();
            self.download(managed, agent, program, sources);
            return Ok(());
        }
        if let Err(err) = agents::set_switch(&managed.data_dir, agent, enabled) {
            return Err(Refused {
                code: "switch_failed",
                message: format!("{err:#}"),
            });
        }
        // A failed download is forgotten; one under way goes on.
        {
            let mut state = self.lock();
            if matches!(state.switching.get(agent), Some(Switching::Failed(_))) {
                state.switching.remove(agent);
            }
        }
        self.reload(&managed);
        self.changed();
        Ok(())
    }

    /// Start downloading `agent`'s pinned program in the background: its
    /// state is `downloading` until it lands or fails.
    fn download(&self, managed: Arc<Managed>, agent: &str, program: manifest::Program, sources: Sources) {
        let total = Platform::current()
            .and_then(|p| program.platforms.get(p.key()))
            .map_or(0, |f| f.archive_size);
        self.lock().switching.insert(
            agent.to_string(),
            Switching::Downloading {
                progress: Progress { done: 0, total },
                pending: None,
            },
        );
        self.changed();
        let (roster, agent) = (self.clone(), agent.to_string());
        tokio::spawn(async move {
            roster.install(managed, agent, program, sources).await;
        });
    }

    /// The host runs (redesign 2026-12 §9.1, "later versions come with
    /// Hennery updates"): every program switched on whose pinned version is
    /// not installed is downloaded now, in the background; what is
    /// installed of it keeps running meanwhile. A failure is `failed`, and
    /// the next switch on tries again.
    pub fn start_upgrades(&self) {
        let Some(managed) = self.managed.clone() else { return };
        let Some(platform) = Platform::current() else { return };
        let Some(sources) = managed.sources.clone() else {
            return;
        };
        let behind: Vec<(String, manifest::Program)> = {
            let state = self.lock();
            managed
                .manifest
                .programs
                .iter()
                .filter(|(name, program)| {
                    program.platforms.contains_key(platform.key())
                        && state
                            .agents
                            .standings
                            .get(*name)
                            .is_some_and(|s| s.enabled && !s.installed && !s.own_cli)
                        && !state.switching.contains_key(*name)
                })
                .map(|(name, program)| (name.clone(), program.clone()))
                .collect()
        };
        for (agent, program) in behind {
            tracing::info!("{agent}: downloading the pinned {}", program.version);
            self.download(managed.clone(), &agent, program, sources.clone());
        }
    }

    async fn install(&self, managed: Arc<Managed>, agent: String, program: manifest::Program, sources: Sources) {
        let layout = match Layout::new(&managed.data_dir) {
            Ok(layout) => layout,
            Err(err) => return self.install_failed(&managed, &agent, format!("{err:#}")),
        };
        let platform = Platform::current().expect("checked by the caller");
        let last = Mutex::new(std::time::Instant::now() - std::time::Duration::from_secs(1));
        let progress = |p: Progress| {
            // Every change, but not more than a few a second.
            let mut last = last.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let now = std::time::Instant::now();
            if p.done != p.total && now.duration_since(*last) < std::time::Duration::from_millis(400) {
                return;
            }
            *last = now;
            if let Some(Switching::Downloading { progress, .. }) = self.lock().switching.get_mut(&agent) {
                *progress = p;
            }
            self.changed();
        };
        let outcome = programs::install(&layout, &agent, &program, platform, &sources, &progress).await;
        // What the owner last asked while it ran.
        let pending = match self.lock().switching.get(&agent) {
            Some(Switching::Downloading { pending, .. }) => *pending,
            _ => None,
        };
        match outcome {
            Ok(_) => {
                // The switch is recorded only now, so a download that failed
                // left the host as it was; turned off meanwhile, the
                // program is installed but stays off.
                let mut on = pending.unwrap_or(true);
                if let Err(err) = agents::set_switch(&managed.data_dir, &agent, on) {
                    return self.install_failed(&managed, &agent, format!("{err:#}"));
                }
                // A switch that came while the file was written is taken
                // now, with the entry gone, so none is lost.
                if let Some(Switching::Downloading {
                    pending: Some(late), ..
                }) = self.lock().switching.remove(&agent)
                    && late != on
                {
                    if let Err(err) = agents::set_switch(&managed.data_dir, &agent, late) {
                        return self.install_failed(&managed, &agent, format!("{err:#}"));
                    }
                    on = late;
                }
                self.reload(&managed);
                self.changed();
                // On and launchable: the host checks the sign-in once now.
                let hook = self
                    .installed
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone();
                if let (true, Some(hook), Some(command)) = (on, hook, self.command(&agent)) {
                    hook(agent.clone(), command, self.profile(&agent));
                }
            }
            Err(err) if pending == Some(false) => {
                tracing::info!("{agent}: the download failed, and it was turned off meanwhile: {err:#}");
                self.lock().switching.remove(&agent);
                self.reload(&managed);
                self.changed();
            }
            Err(err) => self.install_failed(&managed, &agent, format!("{err:#}")),
        }
    }

    fn install_failed(&self, managed: &Managed, agent: &str, why: String) {
        tracing::warn!("{agent} could not be turned on: {why}");
        self.lock().switching.insert(agent.to_string(), Switching::Failed(why));
        // Nothing changed on the host: the switch stays as it was.
        self.reload(managed);
        self.changed();
    }
}

/// Whether `err` is a refused switch, for the frame's code.
pub fn refused(err: &anyhow::Error) -> Option<&Refused> {
    err.downcast_ref::<Refused>()
}

impl Roster {
    /// A refused switch as an error, for callers that want one.
    pub fn switch_or_err(&self, agent: &str, enabled: bool) -> Result<()> {
        match self.switch(agent, enabled) {
            Ok(()) => Ok(()),
            Err(refused) => bail!(refused),
        }
    }
}
