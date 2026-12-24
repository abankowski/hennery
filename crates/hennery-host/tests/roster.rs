//! The live roster (redesign 2026-12 §9.1): a program switched on is
//! downloaded from the fixture server and launched, one switched off is
//! kept but not launched, and the collector hears of every change.

mod support;

use hennery_host::outbox::Outbox;
use hennery_host::roster::{Managed, Roster};
use hennery_host::runtime::agents;
use hennery_host::uplink::Uplink;
use hennery_proto::frames::{AgentState, HostFrame};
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
    // Switched on before the collector asked: nothing is sent.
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
