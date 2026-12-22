//! Host-local Git workspace provisioning. Never changes the source checkout.
use anyhow::{Context, Result, ensure};
use std::path::{Path, PathBuf};
use tokio::process::Command;

#[derive(Debug)]
pub struct CreatedWorkspace {
    pub root: PathBuf,
    pub repository: PathBuf,
    pub branch: String,
    pub base_commit: String,
}

async fn git(source: &Path, args: &[&str]) -> Result<String> {
    let output = crate::git::command(Path::new("git"), source, args, std::env::vars_os())
        .output()
        .await
        .context("running workspace Git")?;
    ensure!(
        output.status.success(),
        "workspace Git operation failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?.trim_end().to_owned())
}

/// Resolve a displayed choice without changing the source checkout.
/// The commit a base stands for, and the branch name it means when it is one
/// (`HEAD`: the current branch; `remote-default`: the remote's default branch).
async fn resolve_preview_base(source: &Path, base: &str) -> Result<(String, Option<String>)> {
    if base != "remote-default" {
        let commit = git(
            source,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{base}^{{commit}}"),
            ],
        )
        .await?;
        // `--abbrev-ref` takes no end-of-options marker: a base that looks
        // like an option has no name.
        let name = if base.starts_with('-') {
            None
        } else {
            git(source, &["rev-parse", "--abbrev-ref", base])
                .await
                .ok()
                .filter(|name| name != "HEAD" && !name.is_empty() && !name.bytes().all(|b| b.is_ascii_hexdigit()))
        };
        return Ok((commit, name));
    }
    let remotes = git(source, &["remote"]).await?;
    let names: Vec<_> = remotes.lines().collect();
    let remote = if names.contains(&"origin") {
        "origin"
    } else {
        ensure!(
            names.len() == 1,
            "Choose an origin remote or configure exactly one remote before using remote default HEAD"
        );
        names[0]
    };
    let advertised = git(source, &["ls-remote", "--symref", "--", remote, "HEAD"]).await?;
    let branch = advertised
        .lines()
        .find_map(|line| line.strip_prefix("ref: ").and_then(|line| line.strip_suffix("\tHEAD")))
        .context("Remote did not advertise a default branch")?;
    ensure!(branch.starts_with("refs/heads/"), "Invalid remote default branch");
    let commit = advertised
        .lines()
        .find_map(|line| {
            line.strip_suffix("\tHEAD")
                .filter(|line| line.len() >= 40 && line.bytes().all(|b| b.is_ascii_hexdigit()))
        })
        .context("Remote did not advertise a HEAD commit")?;
    // Fetch the advertised object, not a local remote-tracking ref that may be stale.
    git(source, &["fetch", "--no-tags", "--", remote, commit]).await?;
    let commit = git(
        source,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{commit}^{{commit}}"),
        ],
    )
    .await?;
    Ok((commit, Some(branch.trim_start_matches("refs/heads/").to_owned())))
}

/// `destination` is selected by the host, never adopted if it already exists.
/// `id` is a generated identifier; refs are resolved to an immutable commit
/// before checkout. A linked worktree always gets a new branch.
pub async fn create(source: &Path, destination: &Path, id: &str, base: &str) -> Result<CreatedWorkspace> {
    ensure!(
        !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
        "invalid workspace id"
    );
    ensure!(destination.is_absolute(), "workspace destination must be absolute");
    ensure!(
        tokio::fs::symlink_metadata(destination)
            .await
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
        "workspace destination already exists or is inaccessible"
    );
    let source = tokio::fs::canonicalize(source).await?;
    let root = git(&source, &["rev-parse", "--show-toplevel"]).await?;
    let revision = format!("{base}^{{commit}}");
    let commit = git(&source, &["rev-parse", "--verify", "--end-of-options", &revision]).await?;
    ensure!(
        commit.len() >= 40 && commit.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid resolved commit"
    );
    let branch = format!("hennery/{id}");
    git(
        &source,
        &[
            "worktree",
            "add",
            "-b",
            &branch,
            destination.to_str().context("non UTF-8 workspace destination")?,
            &commit,
        ],
    )
    .await?;
    Ok(CreatedWorkspace {
        root: destination.to_owned(),
        repository: PathBuf::from(root),
        branch,
        base_commit: commit,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn operator_workspace_outside_roots_preserves_delegation_and_cleanup_fences() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        std::fs::create_dir(&source).unwrap();
        git(&source, &["init", "-q"]).await.unwrap();
        git(
            &source,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "--allow-empty",
                "-qm",
                "initial",
            ],
        )
        .await
        .unwrap();
        let preview = serde_json::json!({"kind":"preview", "id":"operator-test",
            "source":source, "base":"HEAD", "operator_initiated":true});
        assert!(operate(preview, &[]).await.unwrap()["base_commit"].is_string());
        let create = serde_json::json!({"kind":"create", "id":"operator-test",
            "source":source, "base":"HEAD", "operator_initiated":true});
        let mut delegated = create.clone();
        delegated.as_object_mut().unwrap().remove("operator_initiated");
        assert!(
            operate(delegated, &[])
                .await
                .unwrap_err()
                .to_string()
                .contains("outside host roots")
        );
        let created = operate(create, &[]).await.unwrap();
        assert_eq!(created["prepared"], true);
        let root = PathBuf::from(created["root"].as_str().unwrap());
        let inspect = serde_json::json!({"kind":"inspect", "id":"operator-test", "source":source});
        assert_eq!(operate(inspect, &[]).await.unwrap()["root"], created["root"]);
        let cleanup = serde_json::json!({"kind":"cleanup", "id":"operator-test",
            "repository":created["repository"], "root":root});
        tokio::fs::write(root.join("keep"), "local").await.unwrap();
        assert!(
            operate(cleanup.clone(), &[])
                .await
                .unwrap_err()
                .to_string()
                .contains("local files")
        );
        tokio::fs::remove_file(root.join("keep")).await.unwrap();
        assert_eq!(operate(cleanup, &[]).await.unwrap()["removed"], true);
        assert!(source.is_dir());
    }

    #[tokio::test]
    async fn remote_default_uses_advertised_head_and_fetches_commit() {
        let temp = tempfile::tempdir().unwrap();
        let remote = temp.path().join("remote");
        let local = temp.path().join("local");
        std::fs::create_dir(&remote).unwrap();
        git(&remote, &["init", "-q", "-b", "trunk"]).await.unwrap();
        git(
            &remote,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "--allow-empty",
                "-qm",
                "first",
            ],
        )
        .await
        .unwrap();
        git(
            temp.path(),
            &["clone", remote.to_str().unwrap(), local.to_str().unwrap()],
        )
        .await
        .unwrap();
        git(
            &remote,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "--allow-empty",
                "-qm",
                "second",
            ],
        )
        .await
        .unwrap();
        let expected = git(&remote, &["rev-parse", "HEAD"]).await.unwrap();
        let before = git(&local, &["rev-parse", "HEAD"]).await.unwrap();
        assert_eq!(
            resolve_preview_base(&local, "remote-default").await.unwrap(),
            (expected, Some("trunk".to_owned()))
        );
        assert_eq!(git(&local, &["rev-parse", "HEAD"]).await.unwrap(), before);
        assert!(resolve_preview_base(&local, "missing-branch").await.is_err());
    }

    #[test]
    fn preparation_copy_refuses_links_and_enforces_actual_read_budget() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let destination = temp.path().join("destination");
        std::fs::create_dir(&source).unwrap();
        std::fs::create_dir(&destination).unwrap();
        std::fs::write(temp.path().join("outside"), "private").unwrap();
        std::os::unix::fs::symlink(temp.path().join("outside"), source.join("link")).unwrap();
        assert!(copy_preparation_file(&source, &destination, Path::new("link"), 16).is_err());
        assert!(!destination.join("link").exists());
        std::fs::create_dir(source.join("sub")).unwrap();
        std::fs::write(source.join("sub/file"), "content").unwrap();
        std::os::unix::fs::symlink(temp.path(), destination.join("sub")).unwrap();
        assert!(copy_preparation_file(&source, &destination, Path::new("sub/file"), 16).is_err());
        assert!(!temp.path().join("file").exists());
        std::fs::write(source.join("large"), "content").unwrap();
        assert!(copy_preparation_file(&source, &destination, Path::new("large"), 2).is_err());
        assert!(!destination.join("large").exists());
    }

    #[tokio::test]
    async fn provisioning_is_idempotent_and_failed_preparation_remains_inspectable() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("repo");
        tokio::fs::create_dir(&source).await.unwrap();
        git(&source, &["init", "-q"]).await.unwrap();
        tokio::fs::create_dir(source.join("src")).await.unwrap();
        tokio::fs::write(source.join("src/file"), "base").await.unwrap();
        git(&source, &["add", "."]).await.unwrap();
        git(
            &source,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "base",
            ],
        )
        .await
        .unwrap();
        let request = serde_json::json!({"kind":"create","id":"retry","source":source,"base":"HEAD","files":[]});
        let roots = vec![tokio::fs::canonicalize(temp.path()).await.unwrap()];
        let first = operate(request.clone(), &roots).await.unwrap();
        assert_eq!(operate(request.clone(), &roots).await.unwrap(), first);
        let original = PathBuf::from(first["root"].as_str().unwrap());
        git(&source, &["worktree", "remove", original.to_str().unwrap()])
            .await
            .unwrap();
        git(
            &source,
            &[
                "worktree",
                "add",
                "-b",
                "external-replacement",
                original.to_str().unwrap(),
                "HEAD",
            ],
        )
        .await
        .unwrap();
        tokio::fs::write(original.join("keep"), "external work").await.unwrap();
        assert!(
            operate(
                serde_json::json!({"kind":"cleanup","id":"retry","repository":source,"root":original,"discard":true}),
                &roots
            )
            .await
            .is_err()
        );
        assert_eq!(
            tokio::fs::read_to_string(original.join("keep")).await.unwrap(),
            "external work"
        );
        let mut changed = request.clone();
        changed["base"] = "HEAD~1".into();
        assert!(operate(changed, &roots).await.is_err());
        let mut failed = request.clone();
        failed["id"] = "failed".into();
        failed["files"] = serde_json::json!(["missing"]);
        let result = operate(failed, &roots).await.unwrap();
        assert!(result["error"].is_string());
        assert_eq!(
            operate(
                serde_json::json!({"kind":"inspect","id":"failed","source":source}),
                &roots
            )
            .await
            .unwrap(),
            result
        );
        let mut narrow = request;
        narrow["id"] = "outside".into();
        let narrow_root = tokio::fs::canonicalize(source.join("src")).await.unwrap();
        narrow["source"] = serde_json::json!(narrow_root);
        assert!(operate(narrow, &[narrow_root]).await.is_err());
        assert!(!source.join(".git/hennery-workspaces/outside").exists());
    }

    /// A repository at `path` with one commit of `file` and an untracked
    /// `.env`.
    async fn repository_with_env(path: &Path) {
        tokio::fs::create_dir(path).await.unwrap();
        git(path, &["init", "-q", "-b", "main"]).await.unwrap();
        tokio::fs::write(path.join("file"), "base").await.unwrap();
        git(path, &["add", "."]).await.unwrap();
        git(
            path,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "base",
            ],
        )
        .await
        .unwrap();
        tokio::fs::write(path.join(".env"), "SECRET=1").await.unwrap();
    }

    #[tokio::test]
    async fn a_run_again_keeps_files_it_copied_before_and_does_not_overwrite_a_changed_one() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("repo");
        repository_with_env(&source).await;
        let roots = vec![tokio::fs::canonicalize(temp.path()).await.unwrap()];
        let failed = operate(
            serde_json::json!({"kind":"create","id":"env","source":source,"base":"HEAD","files":[".env"],"command":"exit 3"}),
            &roots,
        )
        .await
        .unwrap();
        assert_eq!(failed["prepared"], false);
        let root = PathBuf::from(failed["root"].as_str().unwrap());
        assert_eq!(tokio::fs::read_to_string(root.join(".env")).await.unwrap(), "SECRET=1");
        // The file copied the first time is there unchanged: the run goes on.
        let again = operate(
            serde_json::json!({"kind":"prepare","id":"env","source":source,"files":[".env"],"command":"printf done"}),
            &roots,
        )
        .await
        .unwrap();
        assert_eq!(
            (again["prepared"].clone(), again["output"].clone()),
            (true.into(), "done".into())
        );
        assert_eq!(tokio::fs::read_to_string(root.join(".env")).await.unwrap(), "SECRET=1");
        // Someone changed it in the worktree: it is kept, and the run says so.
        tokio::fs::write(root.join(".env"), "SECRET=2").await.unwrap();
        let kept = operate(
            serde_json::json!({"kind":"prepare","id":"env","source":source,"files":[".env"],"command":"printf done"}),
            &roots,
        )
        .await
        .unwrap();
        assert_eq!(kept["prepared"], false);
        assert!(kept["error"].as_str().unwrap().contains(".env"), "{kept}");
        assert_eq!(tokio::fs::read_to_string(root.join(".env")).await.unwrap(), "SECRET=2");
        // A checked-in file differs from the folder's copy: it is kept too.
        tokio::fs::write(source.join("file"), "edited").await.unwrap();
        let checked_in = operate(
            serde_json::json!({"kind":"prepare","id":"env","source":source,"files":["file"]}),
            &roots,
        )
        .await
        .unwrap();
        assert_eq!(checked_in["prepared"], false);
        assert_eq!(tokio::fs::read_to_string(root.join("file")).await.unwrap(), "base");
    }

    #[tokio::test]
    async fn a_run_again_checks_the_worktree_is_the_one_it_owns() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("repo");
        repository_with_env(&source).await;
        let roots = vec![tokio::fs::canonicalize(temp.path()).await.unwrap()];
        let failed = operate(
            serde_json::json!({"kind":"create","id":"owned","source":source,"base":"HEAD","files":[],"command":"exit 3"}),
            &roots,
        )
        .await
        .unwrap();
        let marker = PathBuf::from(failed["git_dir"].as_str().unwrap()).join("hennery-owner");
        tokio::fs::write(&marker, "someone-else").await.unwrap();
        let error = operate(
            serde_json::json!({"kind":"prepare","id":"owned","source":source,"files":[],"command":"printf done"}),
            &roots,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("ownership"), "{error}");
        let root = PathBuf::from(failed["root"].as_str().unwrap());
        assert!(!root.join("done").exists());
    }

    #[tokio::test]
    async fn a_preparation_keeps_only_the_tail_of_what_the_command_said() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("repo");
        repository_with_env(&source).await;
        let roots = vec![tokio::fs::canonicalize(temp.path()).await.unwrap()];
        let result = operate(
            serde_json::json!({"kind":"create","id":"loud","source":source,"base":"HEAD","files":[],
                "command":"head -c 300000 /dev/zero | tr '\\0' x; echo; echo last-line; echo err-line >&2"}),
            &roots,
        )
        .await
        .unwrap();
        assert_eq!(result["prepared"], true, "{result}");
        let output = result["output"].as_str().unwrap();
        assert_eq!(output.len(), 8192);
        assert!(output.ends_with("last-line\nerr-line\n"), "{output:?}");
    }

    #[tokio::test]
    async fn the_tail_of_a_stream_is_read_in_bounded_memory() {
        let bytes: Vec<u8> = (0..1_000_000u32).map(|i| (i % 251) as u8).collect();
        let kept = tail_bytes(std::io::Cursor::new(bytes.clone()), 8192).await.unwrap();
        assert_eq!(kept, bytes[bytes.len() - 8192..]);
        assert!(kept.capacity() <= 8192 + 2 * TAIL_CHUNK, "{}", kept.capacity());
    }

    #[tokio::test]
    async fn failed_preparation_keeps_its_output_and_can_run_again() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("repo");
        tokio::fs::create_dir(&source).await.unwrap();
        git(&source, &["init", "-q", "-b", "main"]).await.unwrap();
        tokio::fs::write(source.join("file"), "base").await.unwrap();
        git(&source, &["add", "."]).await.unwrap();
        git(
            &source,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "base",
            ],
        )
        .await
        .unwrap();
        let roots = vec![tokio::fs::canonicalize(temp.path()).await.unwrap()];
        tokio::fs::write(source.join("file"), "changed").await.unwrap();
        let preview = operate(
            serde_json::json!({"kind":"preview","id":"p","source":source,"base":"HEAD"}),
            &roots,
        )
        .await
        .unwrap();
        assert_eq!(preview["branch"], "main");
        assert_eq!(preview["base_ref"], "main");
        assert_eq!(preview["dirty"], true);
        let request = serde_json::json!({"kind":"create","id":"prep","source":source,"base":"HEAD","files":[],"command":"echo hello; echo bad >&2; exit 3"});
        let failed = operate(request, &roots).await.unwrap();
        assert_eq!(failed["prepared"], false);
        assert_eq!(failed["exit_code"], 3);
        assert_eq!(failed["output"], "hello\nbad\n");
        assert!(failed["error"].as_str().unwrap().contains("exit code 3"));
        let root = PathBuf::from(failed["root"].as_str().unwrap());
        assert!(root.join("file").exists(), "the worktree is kept");
        let again = operate(
            serde_json::json!({"kind":"prepare","id":"prep","source":source,"files":[],"command":"printf done"}),
            &roots,
        )
        .await
        .unwrap();
        assert_eq!(again["prepared"], true);
        assert!(again.get("error").is_none());
        assert_eq!(again["output"], "done");
        assert_eq!(again["exit_code"], 0);
        assert_eq!(
            operate(
                serde_json::json!({"kind":"inspect","id":"prep","source":source}),
                &roots
            )
            .await
            .unwrap(),
            again
        );
        assert!(
            operate(
                serde_json::json!({"kind":"prepare","id":"never","source":source,"files":[]}),
                &roots
            )
            .await
            .is_err()
        );
    }

    #[tokio::test]
    async fn prepared_workspace_cleanup_keeps_branch_and_refuses_local_files() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("repo");
        tokio::fs::create_dir(&source).await.unwrap();
        git(&source, &["init", "-q"]).await.unwrap();
        tokio::fs::write(source.join("tracked"), "base").await.unwrap();
        tokio::fs::write(source.join(".gitignore"), "/target/\n").await.unwrap();
        git(&source, &["add", "tracked", ".gitignore"]).await.unwrap();
        git(
            &source,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "base",
            ],
        )
        .await
        .unwrap();
        tokio::fs::write(source.join("AGENTS.md"), "local instructions")
            .await
            .unwrap();
        let roots = vec![tokio::fs::canonicalize(temp.path()).await.unwrap()];
        let result = operate(
            serde_json::json!({"kind":"create","id":"prepared","source":source,"base":"HEAD","files":["AGENTS.md"]}),
            &roots,
        )
        .await
        .unwrap();
        let root = PathBuf::from(result["root"].as_str().unwrap());
        assert_eq!(
            tokio::fs::read_to_string(root.join("AGENTS.md")).await.unwrap(),
            "local instructions"
        );
        let cleanup = serde_json::json!({"kind":"cleanup","id":"prepared","repository":source});
        assert!(operate(cleanup.clone(), &roots).await.is_err());
        tokio::fs::remove_file(root.join("AGENTS.md")).await.unwrap();
        tokio::fs::create_dir_all(root.join("target/debug")).await.unwrap();
        tokio::fs::write(root.join("target/debug/local"), "local files")
            .await
            .unwrap();
        assert!(operate(cleanup.clone(), &roots).await.is_err());
        assert_eq!(
            tokio::fs::read_to_string(root.join("target/debug/local"))
                .await
                .unwrap(),
            "local files"
        );
        tokio::fs::remove_dir_all(root.join("target")).await.unwrap();
        assert_eq!(operate(cleanup.clone(), &roots).await.unwrap()["removed"], true);
        assert_eq!(operate(cleanup, &roots).await.unwrap()["removed"], true);
        assert!(
            !git(&source, &["rev-parse", "refs/heads/hennery/prepared"])
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn new_workspace_uses_committed_files_and_keeps_source_changes() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        tokio::fs::create_dir(&source).await.unwrap();
        git(&source, &["init", "-q"]).await.unwrap();
        tokio::fs::write(source.join("file"), "committed").await.unwrap();
        git(&source, &["add", "file"]).await.unwrap();
        git(
            &source,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "initial",
            ],
        )
        .await
        .unwrap();
        tokio::fs::write(source.join("file"), "local changes").await.unwrap();
        let destination = temp.path().join("workspace");
        let created = create(&source, &destination, "test-1", "HEAD").await.unwrap();
        assert_eq!(
            tokio::fs::read_to_string(destination.join("file")).await.unwrap(),
            "committed"
        );
        assert_eq!(
            tokio::fs::read_to_string(source.join("file")).await.unwrap(),
            "local changes"
        );
        assert_eq!(created.branch, "hennery/test-1");
        assert!(create(&source, &destination, "test-2", "HEAD").await.is_err());
    }
}

#[derive(serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Operation {
    Preview {
        id: String,
        source: PathBuf,
        base: String,
    },
    Inspect {
        id: String,
        source: PathBuf,
    },
    Create {
        id: String,
        source: PathBuf,
        base: String,
        #[serde(default)]
        files: Vec<PathBuf>,
        command: Option<String>,
    },
    /// Run the preparation again on a kept worktree whose preparation failed.
    Prepare {
        id: String,
        source: PathBuf,
        #[serde(default)]
        files: Vec<PathBuf>,
        command: Option<String>,
    },
    Cleanup {
        id: String,
        repository: PathBuf,
        root: Option<PathBuf>,
        #[serde(default)]
        discard: bool,
    },
}

/// Operations are host-local and bounded; only persisted ownership records may
/// authorize cleanup. No recursive directory deletion is used.
pub async fn operate(mut value: serde_json::Value, roots: &[PathBuf]) -> Result<serde_json::Value> {
    static OPERATIONS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _operation_guard = OPERATIONS.lock().await;
    // This metadata is authored by the authenticated collector, never forwarded
    // from browser or delegated tool arguments. Absent means delegated authority.
    let operator_initiated: bool = value
        .as_object_mut()
        .and_then(|object| object.remove("operator_initiated"))
        .map(serde_json::from_value)
        .transpose()?
        .unwrap_or(false);
    let operation: Operation = serde_json::from_value(value)?;
    // Recovery may locate existing ownership records after a restart. It cannot
    // create workspaces; cleanup still verifies the exact root and nonce below.
    let owned_operation = matches!(&operation, Operation::Inspect { .. } | Operation::Cleanup { .. });
    let restricted = !operator_initiated && !owned_operation;
    let (id, source) = match &operation {
        Operation::Create { id, source, .. }
        | Operation::Prepare { id, source, .. }
        | Operation::Inspect { id, source }
        | Operation::Preview { id, source, .. } => (id, source),
        Operation::Cleanup { id, repository, .. } => (id, repository),
    };
    ensure!(
        !id.is_empty() && id.len() <= 80 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
        "invalid workspace id"
    );
    let source = tokio::fs::canonicalize(source).await?;
    ensure!(
        !restricted || roots.iter().any(|root| source.starts_with(root)),
        "workspace outside host roots"
    );
    let common = PathBuf::from(git(&source, &["rev-parse", "--path-format=absolute", "--git-common-dir"]).await?);
    if let Operation::Preview { ref base, .. } = operation {
        let (commit, base_ref) = resolve_preview_base(&source, base).await?;
        let branch = git(&source, &["rev-parse", "--abbrev-ref", "HEAD"]).await?;
        let dirty = !git(&source, &["status", "--porcelain"]).await?.is_empty();
        return Ok(serde_json::json!({"base_commit":commit,"branch":branch,"base_ref":base_ref,"dirty":dirty}));
    }
    let common = tokio::fs::canonicalize(common).await?;
    let registry = common.join("hennery-workspaces");
    ensure!(
        !restricted || roots.iter().any(|root| registry.starts_with(root)),
        "generated workspace outside host roots"
    );
    if let Ok(metadata) = tokio::fs::symlink_metadata(&registry).await {
        ensure!(
            metadata.is_dir() && !metadata.file_type().is_symlink(),
            "invalid workspace registry"
        );
    } else {
        ensure!(
            matches!(&operation, Operation::Create { .. }),
            "workspace ownership registry missing"
        );
        tokio::fs::DirBuilder::new().mode(0o700).create(&registry).await?;
    }
    let record = registry.join(format!("{id}.json"));
    match operation {
        Operation::Preview { .. } => unreachable!("preview returned above"),
        Operation::Inspect { .. } => {
            ensure!(
                !tokio::fs::symlink_metadata(&record).await?.file_type().is_symlink(),
                "invalid ownership record"
            );
            Ok(serde_json::from_slice(&tokio::fs::read(&record).await?)?)
        }
        Operation::Create {
            id,
            base,
            files,
            command,
            ..
        } => {
            ensure!(files.len() <= 64, "too many preparation files");
            let repository = PathBuf::from(git(&source, &["rev-parse", "--show-toplevel"]).await?);
            let fingerprint = serde_json::json!({"source":source,"base":base,"files":files,"command":command});
            if tokio::fs::try_exists(&record).await? {
                let mut recorded: serde_json::Value = serde_json::from_slice(&tokio::fs::read(&record).await?)?;
                ensure!(recorded["request"] == fingerprint, "workspace request conflict");
                if recorded["prepared"] != true {
                    recorded["error"] = "workspace preparation did not complete".into();
                }
                return Ok(recorded);
            }
            let destination = registry.join(&id);
            let commit = git(
                &source,
                &[
                    "rev-parse",
                    "--verify",
                    "--end-of-options",
                    &format!("{base}^{{commit}}"),
                ],
            )
            .await?;
            let relative = source.strip_prefix(&repository).context("source outside repository")?;
            let mut result = serde_json::json!({"request":fingerprint,"cwd":destination.join(relative),"prepared":false,"id":id,"root":destination,"repository":common,"branch":format!("hennery/{id}"),"base_commit":commit});
            // Ownership is recorded before preparation, so failed preparation
            // leaves a discoverable workspace rather than an unowned directory.
            use tokio::io::AsyncWriteExt;
            let mut out = tokio::fs::OpenOptions::new()
                .create_new(true)
                .mode(0o600)
                .write(true)
                .open(&record)
                .await?;
            out.write_all(&serde_json::to_vec(&result)?).await?;
            out.sync_all().await?;
            let preparation: Result<()> = async {
                create(&source, &destination, &id, &base).await?;
                let git_dir = tokio::fs::canonicalize(PathBuf::from(
                    git(&destination, &["rev-parse", "--absolute-git-dir"]).await?,
                ))
                .await?;
                let nonce = uuid::Uuid::now_v7().to_string();
                let mut marker = tokio::fs::OpenOptions::new()
                    .create_new(true)
                    .mode(0o600)
                    .write(true)
                    .open(git_dir.join("hennery-owner"))
                    .await?;
                marker.write_all(nonce.as_bytes()).await?;
                marker.sync_all().await?;
                result["git_dir"] = serde_json::json!(git_dir);
                result["ownership_nonce"] = nonce.into();
                tokio::fs::write(&record, serde_json::to_vec(&result)?).await?;
                prepare(&repository, &destination, files, command, &mut result).await
            }
            .await;
            match preparation {
                Ok(()) => result["prepared"] = true.into(),
                Err(err) => result["error"] = err.to_string().into(),
            }
            let pending = record.with_extension("pending");
            tokio::fs::write(&pending, serde_json::to_vec(&result)?).await?;
            tokio::fs::rename(&pending, &record).await?;
            Ok(result)
        }
        Operation::Prepare { id, files, command, .. } => {
            ensure!(files.len() <= 64, "too many preparation files");
            ensure!(
                !tokio::fs::symlink_metadata(&record).await?.file_type().is_symlink(),
                "invalid ownership record"
            );
            let mut result: serde_json::Value = serde_json::from_slice(&tokio::fs::read(&record).await?)?;
            let destination = registry.join(&id);
            ensure!(
                result["root"].as_str() == destination.to_str() && result["git_dir"].is_string(),
                "no kept worktree to prepare"
            );
            // The worktree must be the one this record owns, as for cleanup:
            // the command runs inside it.
            verify_owned(&result, &destination, &common).await?;
            // Addressed like cleanup, by the common dir; the files come from
            // the toplevel of the folder the worktree was made from.
            let origin = PathBuf::from(
                result["request"]["source"]
                    .as_str()
                    .context("invalid recorded request")?,
            );
            let repository = PathBuf::from(git(&origin, &["rev-parse", "--show-toplevel"]).await?);
            result["request"]["files"] = serde_json::json!(files);
            result["request"]["command"] = serde_json::json!(command);
            if let Some(object) = result.as_object_mut() {
                object.remove("error");
                object.remove("output");
                object.remove("exit_code");
            }
            match prepare(&repository, &destination, files, command, &mut result).await {
                Ok(()) => result["prepared"] = true.into(),
                Err(err) => {
                    result["prepared"] = false.into();
                    result["error"] = err.to_string().into()
                }
            }
            let pending = record.with_extension("pending");
            tokio::fs::write(&pending, serde_json::to_vec(&result)?).await?;
            tokio::fs::rename(&pending, &record).await?;
            Ok(result)
        }
        Operation::Cleanup {
            root: ref expected_root,
            discard,
            ..
        } => {
            ensure!(
                !tokio::fs::symlink_metadata(&record).await?.file_type().is_symlink(),
                "invalid ownership record"
            );
            let owned: serde_json::Value = serde_json::from_slice(&tokio::fs::read(&record).await?)?;
            let root = PathBuf::from(owned["root"].as_str().context("invalid recorded workspace")?);
            ensure!(
                root == registry.join(id) && expected_root.as_ref().is_none_or(|expected| *expected == root),
                "workspace ownership mismatch"
            );
            if tokio::fs::try_exists(&root).await? {
                verify_owned(&owned, &root, &common).await?;
                // Ignored files also block cleanup; Git's default remove would
                // otherwise silently discard ignored environment files.
                // A directory entry suffices, even when it contains a large build cache.
                ensure!(
                    discard
                        || git(
                            &root,
                            &["status", "--porcelain", "--untracked-files=normal", "--ignored"]
                        )
                        .await?
                        .is_empty(),
                    "workspace has local files or changes"
                );
                let path = root.to_str().context("invalid root")?;
                if discard {
                    git(&source, &["worktree", "remove", "--force", path]).await?;
                } else {
                    git(&source, &["worktree", "remove", path]).await?;
                }
            }
            Ok(serde_json::json!({"removed":true}))
        }
    }
}

/// Resolve each component exactly once through directory descriptors. Checking
/// symlinks and reopening by pathname would allow a source/checkout swap race.
/// Copy the preparation files into the worktree, then run the command in it.
/// The command's last output and exit code are recorded on `result`, so a
/// failure can be shown and the worktree kept for another try.
/// `root` is the worktree `owned` records, still on the same repository and
/// with its ownership marker: not replaced, moved or taken over.
async fn verify_owned(owned: &serde_json::Value, root: &Path, common: &Path) -> Result<()> {
    let metadata = tokio::fs::symlink_metadata(root).await?;
    ensure!(
        metadata.is_dir() && !metadata.file_type().is_symlink(),
        "workspace root was replaced"
    );
    let actual_common = tokio::fs::canonicalize(PathBuf::from(
        git(root, &["rev-parse", "--path-format=absolute", "--git-common-dir"]).await?,
    ))
    .await?;
    ensure!(actual_common == common, "workspace repository was replaced");
    let git_dir =
        tokio::fs::canonicalize(PathBuf::from(git(root, &["rev-parse", "--absolute-git-dir"]).await?)).await?;
    ensure!(
        owned["git_dir"].as_str() == git_dir.to_str(),
        "workspace identity changed"
    );
    let marker = git_dir.join("hennery-owner");
    ensure!(
        !tokio::fs::symlink_metadata(&marker).await?.file_type().is_symlink(),
        "workspace ownership marker was replaced"
    );
    ensure!(
        owned["ownership_nonce"].as_str() == Some(tokio::fs::read_to_string(marker).await?.as_str()),
        "workspace ownership changed"
    );
    Ok(())
}

async fn prepare(
    repository: &Path,
    destination: &Path,
    files: Vec<PathBuf>,
    command: Option<String>,
    result: &mut serde_json::Value,
) -> Result<()> {
    let mut total = 0u64;

    for file in files {
        ensure!(
            !file.as_os_str().is_empty()
                && file
                    .components()
                    .all(|part| matches!(part, std::path::Component::Normal(_))),
            "invalid preparation path"
        );
        let from = repository.to_owned();
        let to = destination.to_owned();
        let remaining = 16 * 1024 * 1024 - total;
        total += tokio::task::spawn_blocking(move || copy_preparation_file(&from, &to, &file, remaining)).await??;
    }
    if let Some(command) = command {
        ensure!(command.len() <= 8192, "preparation command is too long");
        let mut child = Command::new("sh");
        child
            .arg("-c")
            .arg(&command)
            .current_dir(destination)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        for key in crate::adapter::HOST_SECRET_VARS
            .iter()
            .chain(crate::adapter::HOST_LOG_VARS)
            .chain(crate::adapter::NESTING_VARS)
        {
            child.env_remove(key);
        }
        child.process_group(0);
        let mut child = child.spawn()?;
        struct Group(i32);
        impl Drop for Group {
            fn drop(&mut self) {
                unsafe {
                    libc::killpg(self.0, libc::SIGKILL);
                }
            }
        }
        let _group = Group(child.id().context("preparation process missing")? as i32);
        // Only the tail of each stream is kept, as it is read: a command that
        // says a lot does not hold it all in memory for up to 90 s.
        let stdout = child.stdout.take().context("preparation output missing")?;
        let stderr = child.stderr.take().context("preparation output missing")?;
        let (out, err, status) = tokio::time::timeout(std::time::Duration::from_secs(90), async {
            tokio::join!(
                tail_bytes(stdout, PREPARATION_OUTPUT_LIMIT),
                tail_bytes(stderr, PREPARATION_OUTPUT_LIMIT),
                child.wait()
            )
        })
        .await
        .context("preparation timed out")?;
        let (out, err, status) = (out?, err?, status?);
        let mut text = String::from_utf8_lossy(&out).into_owned();
        if !err.is_empty() {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&String::from_utf8_lossy(&err));
        }
        result["output"] = tail_of(&text, PREPARATION_OUTPUT_LIMIT).into();
        result["exit_code"] = status.code().into();
        ensure!(
            status.success(),
            "preparation command failed{}",
            status
                .code()
                .map(|code| format!(" with exit code {code}"))
                .unwrap_or_default()
        );
    }
    Ok(())
}

/// How much of what a preparation command said is kept.
const PREPARATION_OUTPUT_LIMIT: usize = 8192;
/// How much `tail_bytes` reads at a time.
const TAIL_CHUNK: usize = 4096;

/// The last `limit` bytes `reader` gives, read to its end while holding at
/// most `limit` and one chunk.
async fn tail_bytes<R: tokio::io::AsyncRead + Unpin>(mut reader: R, limit: usize) -> std::io::Result<Vec<u8>> {
    use tokio::io::AsyncReadExt;
    let mut kept = Vec::with_capacity(limit + TAIL_CHUNK);
    let mut chunk = [0u8; TAIL_CHUNK];
    loop {
        let read = reader.read(&mut chunk).await?;
        if read == 0 {
            return Ok(kept);
        }
        kept.extend_from_slice(&chunk[..read]);
        if kept.len() > limit {
            let over = kept.len() - limit;
            kept.drain(..over);
        }
    }
}

/// The last `limit` bytes of `text`, cut at a character boundary.
fn tail_of(text: &str, limit: usize) -> &str {
    if text.len() <= limit {
        return text;
    }
    let mut start = text.len() - limit;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

fn copy_preparation_file(source: &Path, destination: &Path, path: &Path, limit: u64) -> Result<u64> {
    use std::io::{Read, Write};
    use std::os::{
        fd::{AsRawFd, FromRawFd},
        unix::ffi::OsStrExt,
    };
    let io = std::io::Error::from_raw_os_error;
    let mut from = crate::walk::open_root(source).map_err(io)?;
    let mut to = crate::walk::open_root(destination).map_err(io)?;
    let parts: Vec<_> = path.components().collect();
    ensure!(
        !parts.is_empty() && parts.iter().all(|part| matches!(part, std::path::Component::Normal(_))),
        "invalid preparation path"
    );
    for part in &parts[..parts.len() - 1] {
        let name = std::ffi::CString::new(part.as_os_str().as_bytes())?;
        from = crate::walk::open_dir_at(from.as_raw_fd(), &name).map_err(io)?;
        // SAFETY: live parent descriptor and NUL-terminated single component.
        let made = unsafe { libc::mkdirat(to.as_raw_fd(), name.as_ptr(), 0o700) };
        if made < 0 {
            ensure!(
                std::io::Error::last_os_error().raw_os_error() == Some(libc::EEXIST),
                "cannot create preparation directory"
            );
        }
        to = crate::walk::open_dir_at(to.as_raw_fd(), &name).map_err(io)?;
    }
    let name = std::ffi::CString::new(parts.last().unwrap().as_os_str().as_bytes())?;
    // SAFETY: live parent descriptor; O_NOFOLLOW rejects replacement symlinks.
    let input = unsafe {
        libc::openat(
            from.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    ensure!(input >= 0, "cannot open preparation file without following links");
    // SAFETY: this call owns the descriptor returned above.
    let input = unsafe { std::fs::File::from_raw_fd(input) };
    ensure!(input.metadata()?.is_file(), "preparation entry is not a regular file");
    let mut bytes = Vec::new();
    input.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit, "preparation files exceed 16 MiB");
    // SAFETY: live parent descriptor, exclusive creation cannot overwrite a
    // checked-in file or a symlink, and no parent path is resolved again.
    let output = unsafe {
        libc::openat(
            to.as_raw_fd(),
            name.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600,
        )
    };
    if output < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EEXIST) {
        // Already there, from a run before: the same bytes are fine, anything
        // else is someone's work in the worktree, or a checked-in file that
        // differs, and stays as it is.
        // SAFETY: live parent descriptor; O_NOFOLLOW rejects a symlink.
        let existing = unsafe {
            libc::openat(
                to.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
            )
        };
        ensure!(
            existing >= 0,
            "cannot read the preparation file already in the worktree"
        );
        // SAFETY: this call owns the descriptor returned above.
        let existing = unsafe { std::fs::File::from_raw_fd(existing) };
        let mut present = Vec::new();
        if existing.metadata()?.is_file() {
            existing.take(bytes.len() as u64 + 1).read_to_end(&mut present)?;
        }
        ensure!(
            present == bytes,
            "preparation file {} is already in the worktree with other content",
            path.display()
        );
        return Ok(bytes.len() as u64);
    }
    ensure!(output >= 0, "preparation destination exists or is inaccessible");
    // SAFETY: this call owns the descriptor returned above.
    let mut output = unsafe { std::fs::File::from_raw_fd(output) };
    output.write_all(&bytes)?;
    Ok(bytes.len() as u64)
}
