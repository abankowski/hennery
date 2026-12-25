//! The live roster (redesign 2026-12 §9.1): a program switched on is
//! downloaded from the fixture server and launched, one switched off is
//! kept but not launched, and the collector hears of every change.

mod support;

use hennery_host::outbox::Outbox;
use hennery_host::roster::{Managed, Roster};
use hennery_host::runtime::agents;
use hennery_host::uplink::Uplink;
use hennery_proto::frames::{AgentState, HostFrame};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use support::{Fixture, Server, data_dir, here, program_body};

fn host_dir(layout: &hennery_host::runtime::install::Layout) -> std::path::PathBuf {
    let host = layout.adapters().parent().unwrap().to_path_buf();
    std::fs::create_dir_all(&host).unwrap();
    std::fs::write(host.join(hennery_host::identity::CONFIG_FILE), "host_id = \"host-1\"\n").unwrap();
    host
}

async fn next_agents(
    replies: &mut tokio::sync::mpsc::UnboundedReceiver<HostFrame>,
) -> Vec<hennery_proto::frames::AgentReport> {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match replies.recv().await {
                Some(HostFrame::Agents { agents, .. }) => return agents,
                Some(_) => {}
                None => panic!("the uplink closed"),
            }
        }
    })
    .await
    .expect("an agents frame within 10 s")
}

#[tokio::test]
async fn a_program_switched_on_is_downloaded_launched_and_reported() {
    let server = Server::start().await;
    let fixture = Fixture::new("1.0.0").with_program("grok", "1.0.116");
    fixture.serve(&server);
    let (_dir, layout) = data_dir();
    let host = host_dir(&layout);
    let roster = Roster::managed(
        agents::assemble(&host, None, &fixture.manifest),
        Managed {
            data_dir: host.clone(),
            set: None,
            sources: Some(server.sources()),
            manifest: fixture.manifest.clone(),
        },
    );
    let (uplink, mut replies) = Uplink::new(Outbox::open_in_memory().unwrap());
    roster.attach(uplink);
    assert!(!roster.is_fixed());
    assert!(roster.command("grok").is_none());
    let off = roster.report();
    let grok = off.iter().find(|a| a.agent == "grok").unwrap();
    assert!(!grok.enabled && grok.state == AgentState::Off);
    assert_eq!(
        grok.download_size,
        Some(fixture.manifest.programs["grok"].platforms[here().key()].archive_size)
    );
    assert_eq!(grok.version.as_deref(), Some("1.0.116"));
    // Once the program lands switched on, the host's sign-in check runs
    // with its command (redesign 2026-12 §9.1).
    let checked: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
    let seen = checked.clone();
    roster.on_installed(Arc::new(move |agent, command, _profile| {
        seen.lock().unwrap().push((agent, command.program));
    }));
    roster.asked();
    roster.switch("grok", true).unwrap();
    let mut saw_download = false;
    let ready = loop {
        let agents = next_agents(&mut replies).await;
        let grok = agents.iter().find(|a| a.agent == "grok").unwrap().clone();
        match grok.state {
            AgentState::Downloading => {
                saw_download = true;
                assert!(grok.progress.is_some());
            }
            AgentState::Ready => break grok,
            other => panic!("{other:?}: {grok:?}"),
        }
    };
    assert!(saw_download);
    assert!(ready.enabled && ready.download_size.is_none());
    let command = roster.command("grok").expect("launchable");
    assert_eq!(
        checked.lock().unwrap().as_slice(),
        [("grok".to_string(), command.program.clone())]
    );
    assert!(
        command
            .program
            .starts_with(layout.programs().to_string_lossy().as_ref())
    );
    assert_eq!(std::fs::read(&command.program).unwrap(), program_body());
    assert_eq!(command.args, ["--stdio"]);
    assert_eq!(agents::switches(&host).unwrap().get("grok"), Some(&true));
    assert_eq!(roster.names(), ["grok"]);
    assert!(roster.mcp_isolation().0.contains_key("grok"));
    // Off: kept, not launched, refused as `agent_off`.
    roster.switch("grok", false).unwrap();
    let agents = next_agents(&mut replies).await;
    let grok = agents.iter().find(|a| a.agent == "grok").unwrap();
    assert!(!grok.enabled && grok.state == AgentState::Off && grok.download_size.is_none());
    assert!(roster.command("grok").is_none());
    assert!(roster.is_off("grok"));
    assert!(!roster.is_off("claude"));
    assert!(
        command
            .program
            .starts_with(layout.programs().to_string_lossy().as_ref())
    );
    assert!(std::path::Path::new(&command.program).is_file(), "the program stays");
    // On again: nothing to download.
    let before = server.requests().len();
    roster.switch("grok", true).unwrap();
    let agents = next_agents(&mut replies).await;
    assert_eq!(
        agents.iter().find(|a| a.agent == "grok").unwrap().state,
        AgentState::Ready
    );
    assert_eq!(server.requests().len(), before);
    // A name the manifest does not pin is refused; a switch of the same
    // value is a no-op.
    assert_eq!(roster.switch("gemini", true).unwrap_err().code, "unknown_agent");
    assert_eq!(roster.switch("Grok", true).unwrap_err().code, "unknown_agent");
    roster.switch("grok", true).unwrap();
}

#[tokio::test]
async fn a_download_that_fails_leaves_the_switch_off_and_says_why() {
    let server = Server::start().await;
    let fixture = Fixture::new("1.0.0").with_program("grok", "1.0.116");
    // Served: nothing of the program.
    let (_dir, layout) = data_dir();
    let host = host_dir(&layout);
    let roster = Roster::managed(
        agents::assemble(&host, None, &fixture.manifest),
        Managed {
            data_dir: host.clone(),
            set: None,
            sources: Some(server.sources()),
            manifest: fixture.manifest.clone(),
        },
    );
    let (uplink, mut replies) = Uplink::new(Outbox::open_in_memory().unwrap());
    roster.attach(uplink);
    roster.asked();
    roster.switch("grok", true).unwrap();
    let failed = loop {
        let agents = next_agents(&mut replies).await;
        let grok = agents.iter().find(|a| a.agent == "grok").unwrap().clone();
        if grok.state == AgentState::Failed {
            break grok;
        }
        assert_eq!(grok.state, AgentState::Downloading);
    };
    assert!(!failed.enabled, "{failed:?}");
    assert!(failed.note.as_deref().unwrap().contains("HTTP 404"), "{failed:?}");
    assert!(
        !agents::switches(&host).unwrap().contains_key("grok"),
        "nothing recorded"
    );
    assert!(roster.command("grok").is_none());
    assert!(!roster.is_off("grok") || roster.command("grok").is_none());
    // Served now: a second try goes through.
    fixture.serve(&server);
    roster.switch("grok", true).unwrap();
    loop {
        let agents = next_agents(&mut replies).await;
        let grok = agents.iter().find(|a| a.agent == "grok").unwrap().clone();
        if grok.state == AgentState::Ready {
            assert!(grok.note.is_none());
            break;
        }
        assert_eq!(grok.state, AgentState::Downloading, "{grok:?}");
    }
    assert!(roster.command("grok").is_some());
}

#[tokio::test]
async fn an_adapter_of_the_set_can_be_switched_off_and_on_without_a_download() {
    let server = Server::start().await;
    let fixture = Fixture::new("1.0.0");
    fixture.serve(&server);
    let (_dir, layout) = data_dir();
    let host = host_dir(&layout);
    let selection =
        hennery_host::runtime::install::Selection::new(&fixture.manifest, &fixture.hash(), here(), &Default::default())
            .unwrap();
    let prepared = agents::prepare(&host, Some(&selection), Some(&server.sources()), &support::quiet).await;
    let roster = Roster::managed(
        prepared.agents,
        Managed {
            data_dir: host.clone(),
            set: prepared.set,
            sources: Some(server.sources()),
            manifest: fixture.manifest.clone(),
        },
    );
    let (uplink, mut replies) = Uplink::new(Outbox::open_in_memory().unwrap());
    roster.attach(uplink);
    assert_eq!(roster.names(), ["claude", "codex"]);
    roster.asked();
    let before = server.requests().len();
    roster.switch("codex", false).unwrap();
    let agents = next_agents(&mut replies).await;
    let codex = agents.iter().find(|a| a.agent == "codex").unwrap();
    assert!(!codex.enabled && codex.state == AgentState::Off);
    assert_eq!(codex.version.as_deref(), Some("1.0.0"));
    assert_eq!(roster.names(), ["claude"]);
    assert!(roster.is_off("codex"));
    roster.switch("codex", true).unwrap();
    let agents = next_agents(&mut replies).await;
    assert_eq!(
        agents.iter().find(|a| a.agent == "codex").unwrap().state,
        AgentState::Ready
    );
    assert_eq!(roster.names(), ["claude", "codex"]);
    assert_eq!(
        server.requests().len(),
        before,
        "no download for a switch of the set's agents"
    );
    // The embedded grok program is in the fixture's manifest only if pinned there: it is not.
    assert!(agents.iter().all(|a| a.agent != "grok"));
}

fn tarball_path(fixture: &Fixture, agent: &str) -> String {
    format!(
        "/npm/{}",
        fixture.manifest.programs[agent].platforms[here().key()]
            .url
            .strip_prefix("https://registry.npmjs.org/")
            .unwrap()
    )
}

fn managed_roster(host: &std::path::Path, fixture: &Fixture, server: &Server) -> Roster {
    Roster::managed(
        agents::assemble(host, None, &fixture.manifest),
        Managed {
            data_dir: host.to_path_buf(),
            set: None,
            sources: Some(server.sources()),
            manifest: fixture.manifest.clone(),
        },
    )
}

/// Two quick clicks start one download; turned off while it runs, the
/// program lands installed but off, and nothing is recorded as on.
#[tokio::test]
async fn a_switch_during_a_download_is_taken_once_it_lands() {
    let server = Server::start().await;
    let fixture = Fixture::new("1.0.0").with_program("grok", "1.0.116");
    fixture.serve(&server);
    server.delay(&tarball_path(&fixture, "grok"), Duration::from_millis(600));
    let (_dir, layout) = data_dir();
    let host = host_dir(&layout);
    let roster = managed_roster(&host, &fixture, &server);
    let (uplink, mut replies) = Uplink::new(Outbox::open_in_memory().unwrap());
    roster.attach(uplink);
    roster.asked();
    roster.switch("grok", true).unwrap();
    roster.switch("grok", true).unwrap();
    let agents = next_agents(&mut replies).await;
    let grok = agents.iter().find(|a| a.agent == "grok").unwrap();
    assert_eq!(grok.state, AgentState::Downloading);
    assert!(
        grok.enabled && !grok.launchable,
        "a first download: the switch it lands with, nothing to launch yet"
    );
    roster.switch("grok", false).unwrap();
    // Turned off meanwhile: reported off at once, still downloading.
    let agents = next_agents(&mut replies).await;
    let grok = agents.iter().find(|a| a.agent == "grok").unwrap();
    assert!(!grok.enabled && grok.state == AgentState::Downloading, "{grok:?}");
    let landed = loop {
        let agents = next_agents(&mut replies).await;
        let grok = agents.iter().find(|a| a.agent == "grok").unwrap().clone();
        if grok.state != AgentState::Downloading {
            break grok;
        }
    };
    assert_eq!(landed.state, AgentState::Off, "{landed:?}");
    assert!(!landed.enabled && landed.download_size.is_none(), "{landed:?}");
    assert_eq!(agents::switches(&host).unwrap().get("grok"), Some(&false));
    assert!(roster.command("grok").is_none());
    let downloads = server
        .requests()
        .iter()
        .filter(|(p, _)| *p == tarball_path(&fixture, "grok"))
        .count();
    assert_eq!(downloads, 1, "one download for two clicks");
    // On again: installed already, so at once.
    roster.switch("grok", true).unwrap();
    let agents = next_agents(&mut replies).await;
    assert_eq!(
        agents.iter().find(|a| a.agent == "grok").unwrap().state,
        AgentState::Ready
    );
    assert!(roster.command("grok").is_some());
}

/// A collector that goes away during a download hears nothing until the
/// next one asks; the download itself goes on.
#[tokio::test]
async fn a_download_outlives_the_connection_and_the_next_collector_hears_of_it_when_it_asks() {
    let server = Server::start().await;
    let fixture = Fixture::new("1.0.0").with_program("grok", "1.0.116");
    fixture.serve(&server);
    server.delay(&tarball_path(&fixture, "grok"), Duration::from_millis(600));
    let (_dir, layout) = data_dir();
    let host = host_dir(&layout);
    let roster = managed_roster(&host, &fixture, &server);
    let (uplink, mut replies) = Uplink::new(Outbox::open_in_memory().unwrap());
    roster.attach(uplink);
    roster.asked();
    roster.switch("grok", true).unwrap();
    let agents = next_agents(&mut replies).await;
    assert_eq!(
        agents.iter().find(|a| a.agent == "grok").unwrap().state,
        AgentState::Downloading
    );
    // The connection ends: a new one, whose collector has not asked.
    roster.new_connection();
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert!(replies.try_recv().is_err(), "nothing is sent unasked");
    assert!(roster.command("grok").is_some(), "the download landed meanwhile");
    let report = roster.report();
    assert_eq!(
        report.iter().find(|a| a.agent == "grok").unwrap().state,
        AgentState::Ready
    );
    // It asks: from now on it hears of every change.
    roster.asked();
    roster.switch("grok", false).unwrap();
    let agents = next_agents(&mut replies).await;
    assert_eq!(
        agents.iter().find(|a| a.agent == "grok").unwrap().state,
        AgentState::Off
    );
}

/// A Hennery update pinned a newer version: the installed one runs until
/// the pinned one is downloaded in the background after the start.
#[tokio::test]
async fn a_program_behind_its_pin_runs_and_is_upgraded_after_the_start() {
    let server = Server::start().await;
    let old = Fixture::new("1.0.0").with_program("grok", "1.0.100");
    let new = Fixture::new("1.0.0").with_program("grok", "1.0.116");
    old.serve(&server);
    let (_dir, layout) = data_dir();
    let host = host_dir(&layout);
    let before = hennery_host::runtime::programs::install(
        &layout,
        "grok",
        &old.manifest.programs["grok"],
        here(),
        &server.sources(),
        &|_| {},
    )
    .await
    .unwrap();
    agents::set_switch(&host, "grok", true).unwrap();
    // The host starts on the new pin: the old version is launchable now.
    let roster = managed_roster(&host, &new, &server);
    assert_eq!(
        roster.command("grok").unwrap().program,
        before.program.to_string_lossy()
    );
    let (uplink, mut replies) = Uplink::new(Outbox::open_in_memory().unwrap());
    roster.attach(uplink);
    // Served late: the first upgrade fails and says so; the switch stays on.
    roster.start_upgrades();
    roster.asked();
    let failed = loop {
        let agents = next_agents(&mut replies).await;
        let grok = agents.iter().find(|a| a.agent == "grok").unwrap().clone();
        if grok.state == AgentState::Failed {
            break grok;
        }
        assert_eq!(grok.state, AgentState::Downloading, "{grok:?}");
        // The installed version keeps running while the pinned one downloads.
        assert!(grok.launchable && grok.enabled, "{grok:?}");
        assert_eq!(grok.version.as_deref(), Some("1.0.100"));
        assert!(
            grok.note.as_deref().unwrap().contains("until the pinned 1.0.116"),
            "{grok:?}"
        );
    };
    assert!(failed.enabled && failed.launchable, "{failed:?}");
    assert_eq!(failed.version.as_deref(), Some("1.0.100"));
    assert!(failed.note.as_deref().unwrap().contains("404"), "{failed:?}");
    assert_eq!(
        roster.command("grok").unwrap().program,
        before.program.to_string_lossy()
    );
    // Try again (a switch on), now served.
    new.serve(&server);
    roster.switch("grok", true).unwrap();
    let ready = loop {
        let agents = next_agents(&mut replies).await;
        let grok = agents.iter().find(|a| a.agent == "grok").unwrap().clone();
        if grok.state == AgentState::Ready {
            break grok;
        }
        assert_eq!(grok.state, AgentState::Downloading, "{grok:?}");
    };
    assert_eq!(ready.version.as_deref(), Some("1.0.116"));
    assert!(ready.note.is_none() && ready.launchable);
    let after = roster.command("grok").unwrap();
    assert_ne!(after.program, before.program.to_string_lossy());
    assert!(
        before.program.is_file(),
        "the older version stays until the next host start"
    );
    assert_eq!(agents::switches(&host).unwrap().get("grok"), Some(&true));
}

/// Turned off while a newer pinned version downloads: the switch is
/// recorded at once (the installed version is launchable, so nothing waits
/// for the landing), new sessions are refused, and the download finishes
/// with the program off. On again then needs no download.
#[tokio::test]
async fn an_off_during_an_upgrade_download_is_recorded_at_once() {
    let server = Server::start().await;
    let old = Fixture::new("1.0.0").with_program("grok", "1.0.100");
    let new = Fixture::new("1.0.0").with_program("grok", "1.0.116");
    old.serve(&server);
    let (_dir, layout) = data_dir();
    let host = host_dir(&layout);
    hennery_host::runtime::programs::install(
        &layout,
        "grok",
        &old.manifest.programs["grok"],
        here(),
        &server.sources(),
        &|_| {},
    )
    .await
    .unwrap();
    agents::set_switch(&host, "grok", true).unwrap();
    new.serve(&server);
    server.delay(&tarball_path(&new, "grok"), Duration::from_millis(600));
    let roster = managed_roster(&host, &new, &server);
    let (uplink, mut replies) = Uplink::new(Outbox::open_in_memory().unwrap());
    roster.attach(uplink);
    roster.asked();
    roster.start_upgrades();
    let agents = next_agents(&mut replies).await;
    let grok = agents.iter().find(|a| a.agent == "grok").unwrap();
    assert!(
        grok.state == AgentState::Downloading && grok.enabled && grok.launchable,
        "{grok:?}"
    );
    roster.switch("grok", false).unwrap();
    assert_eq!(agents::switches(&host).unwrap().get("grok"), Some(&false));
    assert!(roster.is_off("grok"));
    let off = loop {
        let agents = next_agents(&mut replies).await;
        let grok = agents.iter().find(|a| a.agent == "grok").unwrap().clone();
        assert!(!grok.enabled && !grok.launchable, "{grok:?}");
        if grok.state == AgentState::Off {
            break grok;
        }
        assert_eq!(grok.state, AgentState::Downloading, "{grok:?}");
    };
    assert_eq!(off.version.as_deref(), Some("1.0.116"), "{off:?}");
    assert_eq!(agents::switches(&host).unwrap().get("grok"), Some(&false));
    // On again: the pinned version is installed, nothing is downloaded.
    let downloads = server
        .requests()
        .iter()
        .filter(|(p, _)| p == &tarball_path(&new, "grok"))
        .count();
    roster.switch("grok", true).unwrap();
    let agents = next_agents(&mut replies).await;
    let grok = agents.iter().find(|a| a.agent == "grok").unwrap();
    assert!(grok.state == AgentState::Ready && grok.launchable, "{grok:?}");
    assert_eq!(grok.version.as_deref(), Some("1.0.116"));
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|(p, _)| p == &tarball_path(&new, "grok"))
            .count(),
        downloads
    );
}
