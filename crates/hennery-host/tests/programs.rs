//! Programs an owner turns on per host (redesign 2026-12 §9.1): installed
//! from fixture packages served from loopback, decompressed and checked.

mod support;

use hennery_host::runtime::agents;
use hennery_host::runtime::install::Layout;
use hennery_host::runtime::programs::{self, Progress};
use std::os::unix::fs::PermissionsExt;
use std::sync::Mutex;
use support::{Fixture, Server, data_dir, here, program_body, quiet};

fn host_dir(layout: &Layout) -> std::path::PathBuf {
    layout.adapters().parent().unwrap().to_path_buf()
}

#[tokio::test]
async fn a_program_is_downloaded_decompressed_checked_and_recorded() {
    let server = Server::start().await;
    let fixture = Fixture::new("1.0.0").with_program("grok", "1.0.116");
    fixture.serve(&server);
    let (_dir, layout) = data_dir();
    let program = &fixture.manifest.programs["grok"];
    assert_eq!(programs::installed(&layout, "grok", program, here()).unwrap(), None);
    let seen = Mutex::new(Vec::new());
    let progress = |p: Progress| seen.lock().unwrap().push(p);
    let installed = programs::install(&layout, "grok", program, here(), &server.sources(), &progress)
        .await
        .unwrap();
    assert_eq!(installed.version, "1.0.116");
    assert_eq!(installed.program, installed.path.join("bin/grok"));
    assert!(installed.path.starts_with(layout.programs()));
    assert_eq!(std::fs::read(&installed.program).unwrap(), program_body());
    assert_eq!(
        std::fs::metadata(&installed.program).unwrap().permissions().mode() & 0o777,
        0o755
    );
    // Only the program is kept: not the package, not the download.
    assert!(!installed.path.join("package").exists());
    assert_eq!(std::fs::read_dir(layout.downloads()).unwrap().count(), 0);
    let total = program.platforms[here().key()].archive_size;
    let seen = seen.lock().unwrap().clone();
    assert!(seen.iter().all(|p| p.total == total && p.done <= total), "{seen:?}");
    assert_eq!(seen.last().unwrap().done, total);
    assert_eq!(
        programs::installed(&layout, "grok", program, here()).unwrap(),
        Some(installed.clone())
    );
    // Installing again downloads nothing.
    let before = server.requests().len();
    let again = programs::install(&layout, "grok", program, here(), &server.sources(), &|_| {})
        .await
        .unwrap();
    assert_eq!(again, installed);
    assert_eq!(server.requests().len(), before);
    let command = programs::command(&installed, program);
    assert_eq!(command.program, installed.program.to_string_lossy());
    assert_eq!(command.args, ["--stdio"]);
}

#[tokio::test]
async fn a_program_with_another_digest_leaves_nothing_installed() {
    let server = Server::start().await;
    let mut fixture = Fixture::new("1.0.0").with_program("grok", "1.0.116");
    fixture.serve(&server);
    let (_dir, layout) = data_dir();
    let wrong = fixture.manifest.programs.get_mut("grok").unwrap();
    wrong.platforms.get_mut(here().key()).unwrap().sha256 = "cd".repeat(32);
    let program = &fixture.manifest.programs["grok"];
    let err = format!(
        "{:#}",
        programs::install(&layout, "grok", program, here(), &server.sources(), &|_| {})
            .await
            .unwrap_err()
    );
    assert!(err.contains("digest"), "{err}");
    assert_eq!(programs::installed(&layout, "grok", program, here()).unwrap(), None);
    // Nothing of it stays but the download, which resumes next time.
    assert_eq!(std::fs::read_dir(layout.programs()).unwrap().count(), 0);
    assert_eq!(std::fs::read_dir(layout.downloads()).unwrap().count(), 1);
    // A tarball that is not the pinned one is refused before extraction.
    let mut fixture = Fixture::new("1.0.0").with_program("grok", "1.0.116");
    let path = format!(
        "/npm/{}",
        fixture.manifest.programs["grok"].platforms[here().key()]
            .url
            .strip_prefix("https://registry.npmjs.org/")
            .unwrap()
    );
    fixture.bodies.insert(path.clone(), b"not the package".to_vec());
    fixture
        .manifest
        .programs
        .get_mut("grok")
        .unwrap()
        .platforms
        .get_mut(here().key())
        .unwrap()
        .archive_size = 15;
    fixture.serve(&server);
    let err = format!(
        "{:#}",
        programs::install(
            &layout,
            "grok",
            &fixture.manifest.programs["grok"],
            here(),
            &server.sources(),
            &|_| {}
        )
        .await
        .unwrap_err()
    );
    assert!(err.contains("does not match the digest"), "{err}");
}

#[tokio::test]
async fn an_older_version_stays_until_the_next_host_start() {
    let server = Server::start().await;
    let old = Fixture::new("1.0.0").with_program("grok", "1.0.100");
    let new = Fixture::new("1.0.0").with_program("grok", "1.0.116");
    old.serve(&server);
    new.serve(&server);
    let (_dir, layout) = data_dir();
    let first = programs::install(
        &layout,
        "grok",
        &old.manifest.programs["grok"],
        here(),
        &server.sources(),
        &|_| {},
    )
    .await
    .unwrap();
    let second = programs::install(
        &layout,
        "grok",
        &new.manifest.programs["grok"],
        here(),
        &server.sources(),
        &|_| {},
    )
    .await
    .unwrap();
    assert_ne!(first.path, second.path);
    assert!(first.path.exists(), "a session may still run the older version");
    assert!(second.program.is_file());
    // The newest version, whatever is pinned.
    assert_eq!(programs::installed_any(&layout, "grok").unwrap(), Some(second.clone()));
    // At a host start, with the pinned version installed, the older goes.
    std::fs::create_dir(layout.programs().join(".staging-grok-leftover")).unwrap();
    programs::collect_at_start(&layout, &new.manifest, here());
    assert!(!first.path.exists());
    assert!(second.path.exists());
    assert!(!layout.programs().join(".staging-grok-leftover").exists());
    // With a newer pin not installed yet, the newest installed stays.
    let newer = Fixture::new("1.0.0").with_program("grok", "1.0.120");
    programs::collect_at_start(&layout, &newer.manifest, here());
    assert!(second.path.exists());
    assert_eq!(programs::installed_any(&layout, "grok").unwrap(), Some(second));
}

#[tokio::test]
async fn a_switched_on_program_is_launched_and_a_switched_off_adapter_is_not() {
    let server = Server::start().await;
    let fixture = Fixture::new("1.0.0").with_program("grok", "1.0.116");
    fixture.serve(&server);
    let (_dir, layout) = data_dir();
    let host = host_dir(&layout);
    std::fs::create_dir_all(&host).unwrap();
    // A pairing stands in host.toml; the switches sit beside it.
    std::fs::write(host.join(hennery_host::identity::CONFIG_FILE), "host_id = \"host-1\"\n").unwrap();
    let program = &fixture.manifest.programs["grok"];
    let installed = programs::install(&layout, "grok", program, here(), &server.sources(), &|_| {})
        .await
        .unwrap();
    // Off by default, even when installed.
    let mut agents = agents::Agents::default();
    agents.add_programs(
        Some(&layout),
        &fixture.manifest,
        Some(here()),
        &agents::switches(&host).unwrap(),
    );
    assert!(!agents.agents.contains_key("grok"));
    let standing = &agents.standings["grok"];
    assert!(!standing.enabled && standing.installed && standing.download_size.is_none());
    assert_eq!(standing.version.as_deref(), Some("1.0.116"));
    // Switched on: launched by its absolute path with the manifest's arguments.
    agents::set_switch(&host, "grok", true).unwrap();
    let mut agents = agents::Agents::default();
    agents.add_programs(
        Some(&layout),
        &fixture.manifest,
        Some(here()),
        &agents::switches(&host).unwrap(),
    );
    assert_eq!(agents.agents["grok"].program, installed.program.to_string_lossy());
    assert_eq!(agents.agents["grok"].args, ["--stdio"]);
    assert_eq!(agents.profiles["grok"], hennery_host::profile::Profile::Generic);
    assert!(agents.standings["grok"].enabled);
    // Switched on but not installed: a standing with a note, not launched.
    let (_other, other_layout) = data_dir();
    let mut agents = agents::Agents::default();
    agents.add_programs(
        Some(&other_layout),
        &fixture.manifest,
        Some(here()),
        &agents::switches(&host).unwrap(),
    );
    assert!(!agents.agents.contains_key("grok"));
    let standing = &agents.standings["grok"];
    assert!(standing.enabled && !standing.installed);
    assert_eq!(
        standing.download_size,
        Some(program.platforms[here().key()].archive_size)
    );
    assert!(standing.note.as_deref().unwrap().contains("not installed"));
    // A newer pin with the older version installed: the older runs, with a
    // note, until the pinned one is downloaded.
    let newer = Fixture::new("1.0.0").with_program("grok", "1.0.120");
    let mut agents = agents::Agents::default();
    agents.add_programs(
        Some(&layout),
        &newer.manifest,
        Some(here()),
        &agents::switches(&host).unwrap(),
    );
    assert_eq!(agents.agents["grok"].program, installed.program.to_string_lossy());
    let standing = &agents.standings["grok"];
    assert!(standing.enabled && !standing.installed);
    assert_eq!(standing.version.as_deref(), Some("1.0.116"));
    assert!(standing.note.as_deref().unwrap().contains("until the pinned 1.0.120"));
    // An adapter of the set switched off keeps its standing and is not launched.
    agents::set_switch(&host, "codex", false).unwrap();
    let selection =
        hennery_host::runtime::install::Selection::new(&fixture.manifest, &fixture.hash(), here(), &Default::default())
            .unwrap();
    let prepared = agents::prepare(&host, Some(&selection), Some(&server.sources()), &quiet).await;
    assert!(prepared.agents.agents.contains_key("claude"));
    assert!(!prepared.agents.agents.contains_key("codex"));
    assert!(!prepared.agents.profiles.contains_key("codex"));
    let codex = &prepared.agents.standings["codex"];
    assert!(!codex.enabled && codex.installed && !codex.own_cli);
    assert_eq!(codex.version.as_deref(), Some("1.0.0"));
    assert!(prepared.agents.standings["claude"].enabled);
    // The set's assembly again, as a switch change does it, agrees.
    agents::set_switch(&host, "codex", true).unwrap();
    let again = agents::assemble(&host, prepared.set.as_ref(), &fixture.manifest);
    assert!(again.agents.contains_key("codex"));
    assert!(again.standings["codex"].enabled);
    let switches = agents::switches(&host).unwrap();
    assert_eq!(switches.get("codex"), Some(&true));
    assert_eq!(switches.get("grok"), Some(&true));
    assert!(agents::set_switch(&host, "Bad Name", true).is_err());
}
