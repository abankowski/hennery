//! Durable workspace ownership and admission fencing.

static CLEANUP_OPERATIONS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const BLOCKED_CLEANUP_RETRY_SECS: i64 = 300;
/// A preparation the collector did not see end (it restarted meanwhile) is
/// given up after this long: the host's probe ends within two minutes.
const PREPARING_STALE_SECS: i64 = 300;
/// A preparation the collector lost sight of (it restarted, or the host
/// fell silent and may still be at work) is given up after
/// `PREPARING_STALE_SECS` since it was taken: the worktree is kept, for
/// another try.
const PREPARING_STALE_SQL: &str = "UPDATE session_workspaces SET state='failed'
    WHERE owner_id = ?1 AND state='preparing' AND last_attempt < unixepoch() - ?2";
/// Take a kept worktree for another preparation: only one whose preparation
/// failed and that no session works in, and only once at a time.
const PREPARE_CLAIM_SQL: &str = "UPDATE session_workspaces SET state='preparing',last_attempt=unixepoch()
    WHERE owner_id = ?1 AND id = ?2 AND state='failed'
    AND NOT EXISTS(SELECT 1 FROM session_workspace_members m WHERE m.owner_id = ?1 AND m.workspace_id = ?2)";
/// Take a kept worktree for a start in it (`adopt`): one whose state is
/// still what the caller saw (`failed` or `ready`) and that no session works
/// in, and only once at a time. It is `preparing` meanwhile, like one being
/// prepared, so that nothing else runs in it.
const ADOPT_CLAIM_SQL: &str = "UPDATE session_workspaces SET state='preparing',last_attempt=unixepoch()
    WHERE owner_id = ?1 AND id = ?2 AND host_id = ?3 AND state = ?4 AND state IN ('failed','ready')
    AND NOT EXISTS(SELECT 1 FROM session_workspace_members m WHERE m.owner_id = ?1 AND m.workspace_id = ?2)";
/// Write what the preparation (or adoption) came to, unless the worktree
/// moved on meanwhile.
const PREPARE_RESULT_SQL: &str = "UPDATE session_workspaces SET state = ?3,last_attempt=unixepoch()
    WHERE owner_id = ?1 AND id = ?2 AND state='preparing'";
/// Take a kept worktree for removal: one that is blocked or whose
/// preparation failed, that no session works in.
const DISCARD_CLAIM_SQL: &str = "UPDATE session_workspaces SET state='cleanup_running',last_attempt=unixepoch()
    WHERE owner_id = ?1 AND id = ?2 AND state IN ('blocked','failed')
    AND NOT EXISTS(SELECT 1 FROM session_workspace_members m WHERE m.owner_id = ?1 AND m.workspace_id = ?2)";
/// Provisioning can succeed before launch admission later fails. Give
/// admission ten minutes, then reclaim only unused registered workspaces. A
/// kept worktree made ready again (adopted or prepared: `last_attempt` is
/// then) gets its ten minutes too.
const UNUSED_READY_SQL: &str = "UPDATE session_workspaces SET state='cleanup_pending' WHERE owner_id = ?1 AND state='ready'
    AND created_at<unixepoch()-600 AND last_attempt<unixepoch()-600 AND NOT EXISTS(SELECT 1 FROM session_workspace_members m WHERE m.owner_id=session_workspaces.owner_id AND m.workspace_id=session_workspaces.id)";
const CLEANUP_JOBS_SQL: &str = "SELECT id,host_id,repository,root FROM session_workspaces w WHERE owner_id = ?1
    AND state IN ('cleanup_pending','blocked','failed','cleanup_running')
    AND (state <> 'blocked' OR last_attempt <= unixepoch() - ?2)
    AND (state <> 'failed' OR last_attempt <= unixepoch() - 86400)
    AND NOT EXISTS(SELECT 1 FROM session_workspace_members m WHERE m.owner_id=w.owner_id AND m.workspace_id=w.id)
    ORDER BY last_attempt,id LIMIT 16";

use crate::store::Store;
use anyhow::{Result, ensure};
use hennery_kernel::json::ApiJson;
use rusqlite::{OptionalExtension, params};

pub struct WorkspaceRegistration<'a> {
    pub profile_source: &'a str,
    pub id: &'a str,
    pub host_id: &'a str,
    pub root: &'a str,
    pub repository: &'a str,
    pub branch: &'a str,
    pub base_commit: &'a str,
}

impl Store {
    /// Called only after the host confirms creation and canonical paths.
    pub fn register_workspace(&self, workspace: WorkspaceRegistration<'_>) -> Result<()> {
        ensure!(
            hennery_kernel::hats::is_canonical(workspace.root),
            "invalid workspace root"
        );
        ensure!(
            hennery_kernel::hats::is_canonical(workspace.repository),
            "invalid repository root"
        );
        ensure!(workspace.root != "/", "workspace root cannot be the filesystem root");
        self.conn().execute(
            "INSERT INTO session_workspaces(owner_id,host_id,id,root,repository,branch,base_commit,profile_source)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8) ON CONFLICT(owner_id,id) DO NOTHING",
            params![
                self.owner_id(),
                workspace.host_id,
                workspace.id,
                workspace.root,
                workspace.repository,
                workspace.branch,
                workspace.base_commit,
                workspace.profile_source
            ],
        )?;
        Ok(())
    }

    /// Acquires the deletion fence atomically. A false result means either
    /// retained users or another worker already holds/completed the operation.
    pub fn claim_workspace_cleanup(&self, id: &str) -> Result<bool> {
        Ok(self.conn().execute(
            "UPDATE session_workspaces SET state='cleanup_running',last_attempt=unixepoch()
             WHERE owner_id = ?1 AND id = ?2 AND state IN ('cleanup_pending','blocked','failed','cleanup_running')
             AND NOT EXISTS(SELECT 1 FROM session_workspace_members m
                 WHERE m.owner_id = ?1 AND m.workspace_id = ?2)",
            params![self.owner_id(), id],
        )? == 1)
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CreateRequest {
    pub id: Option<String>,
    pub host_id: String,
    pub cwd: String,
    pub base: String,
    #[serde(default)]
    pub files: Vec<String>,
    pub command: Option<String>,
}

/// A start that left a kept worktree: its preparation failed after the
/// checkout. Callers tell it from other refusals by downcasting.
#[derive(Debug)]
pub(crate) struct PreparationFailed(pub hennery_proto::rest::WorkspacePreparationFailure);
impl std::fmt::Display for PreparationFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0.error)
    }
}
impl std::error::Error for PreparationFailed {}

fn preparation_failure(
    id: &str,
    root: &str,
    branch: &str,
    command: Option<String>,
    result: &serde_json::Value,
    message: &str,
) -> anyhow::Error {
    PreparationFailed(hennery_proto::rest::WorkspacePreparationFailure {
        workspace_id: id.to_owned(),
        root: root.to_owned(),
        branch: branch.to_owned(),
        cwd: result["cwd"].as_str().unwrap_or(root).to_owned(),
        command,
        error: message.to_owned(),
        output: result["output"].as_str().map(str::to_owned),
        exit_code: result["exit_code"].as_i64(),
    })
    .into()
}

/// Omit new metadata entirely for delegated requests and older hosts, whose
/// operation parser rejects unknown fields. Only collector decisions reach here.
fn operator_workspace_operation(mut operation: serde_json::Value, authorized: bool) -> serde_json::Value {
    if authorized {
        operation["operator_initiated"] = true.into();
    }
    operation
}

pub(crate) async fn provision(
    state: &crate::AppState,
    mut request: CreateRequest,
    operator_initiated: bool,
) -> anyhow::Result<String> {
    use hennery_proto::frames::{CollectorFrame, HostFrame};
    let source = crate::resolve::resolve_on_host(state, &request.host_id, &request.cwd)
        .await
        .map_err(|e| anyhow::anyhow!("source resolution failed: {e:?}"))?;
    let profile_key = workspace_profile_key(&state.store, &request.host_id, &source.canonical)?;
    if request.files.is_empty() && request.command.is_none() {
        use rusqlite::OptionalExtension;
        let profile: Option<(String, Option<String>)> = state
            .store
            .conn()
            .query_row(
                "SELECT files,command FROM workspace_profiles WHERE owner_id = ?1 AND host_id = ?2 AND source = ?3",
                params![state.store.owner_id(), request.host_id, profile_key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((files, command)) = profile {
            request.files = serde_json::from_str(&files)?;
            request.command = command;
        }
    }
    let hat = state.hosts.session_hat(&request.host_id, &source.canonical)?;
    ensure!(
        matches!(hat, Some(hennery_kernel::hats::SessionHat::Decided(_))),
        "ambiguous source hat"
    );
    let id = request.id.unwrap_or_else(|| uuid::Uuid::now_v7().to_string());
    state.store.conn().execute(
        "INSERT OR IGNORE INTO workspace_provisioning(owner_id,id,host_id,source) VALUES(?1,?2,?3,?4)",
        params![state.store.owner_id(), id, request.host_id, source.canonical],
    )?;
    let operator_authorized = operator_initiated
        && state
            .hub
            .has_capability(&request.host_id, hennery_proto::frames::Capability::OperatorWorkspaces);
    let frame = CollectorFrame::Workspace {
        request_id: id.clone(),
        operation: operator_workspace_operation(
            serde_json::json!({
                "kind":"create", "id":id,"source":source.canonical,"base":request.base,"files":request.files,"command":request.command
            }),
            operator_authorized,
        ),
    };
    let reply = state
        .hub
        .probe(&request.host_id, &id, frame, std::time::Duration::from_secs(120))
        .await
        .map_err(|e| anyhow::anyhow!("workspace delivery: {e:?}"))?;
    let HostFrame::WorkspaceResult { result, .. } = reply else {
        anyhow::bail!("invalid workspace response")
    };
    let field = |name: &str| {
        result[name]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("missing workspace {name}"))
    };
    let root = field("root")?;
    state.store.register_workspace(WorkspaceRegistration {
        profile_source: &profile_key,
        id: &id,
        host_id: &request.host_id,
        root,
        repository: field("repository")?,
        branch: field("branch")?,
        base_commit: field("base_commit")?,
    })?;
    state.store.conn().execute(
        "DELETE FROM workspace_provisioning WHERE owner_id = ?1 AND id = ?2",
        params![state.store.owner_id(), id],
    )?;
    if let Some(message) = result["error"].as_str() {
        // Registered `ready` a moment ago under a fresh id: nothing else can
        // have taken it, and the write says so rather than assume it.
        state.store.conn().execute(
            "UPDATE session_workspaces SET state='failed',last_attempt=unixepoch() WHERE owner_id = ?1 AND id = ?2 AND state='ready'",
            params![state.store.owner_id(), id],
        )?;
        // A checked-out worktree is kept for another try; a failed checkout
        // left nothing to keep, and a host without `prepare` cannot try again.
        if result["git_dir"].is_string()
            && state
                .hub
                .has_capability(&request.host_id, hennery_proto::frames::Capability::WorkspacePrepare)
        {
            return Err(preparation_failure(
                &id,
                root,
                field("branch")?,
                request.command.clone(),
                &result,
                message,
            ));
        }
        anyhow::bail!("{message}");
    }
    // Generated paths do not grant access to a different hat.
    ensure!(
        state.hosts.session_hat(&request.host_id, root)? == hat,
        "workspace hat mismatch"
    );
    Ok(result["cwd"].as_str().unwrap_or(root).to_owned())
}

/// Start in a kept worktree (its preparation failed or is skipped): the
/// session's directory is the source directory's place inside it.
pub(crate) async fn adopt(
    state: &crate::AppState,
    host_id: &str,
    cwd: &str,
    workspace_id: &str,
) -> anyhow::Result<String> {
    use hennery_proto::frames::{CollectorFrame, HostFrame};
    use rusqlite::OptionalExtension;
    let row: Option<(String, String, String, i64)> = state
        .store
        .conn()
        .query_row(
            "SELECT w.root,w.repository,w.state,
             (SELECT count(*) FROM session_workspace_members m WHERE m.owner_id=w.owner_id AND m.workspace_id=w.id)
             FROM session_workspaces w WHERE w.owner_id = ?1 AND w.id = ?2 AND w.host_id = ?3",
            params![state.store.owner_id(), workspace_id, host_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let (root, repository, workspace_state, users) = row.ok_or_else(|| anyhow::anyhow!("no such worktree"))?;
    ensure!(
        matches!(workspace_state.as_str(), "failed" | "ready"),
        "the worktree is not available any more"
    );
    ensure!(users == 0, "the worktree is in use");
    let source = crate::resolve::resolve_on_host(state, host_id, cwd)
        .await
        .map_err(|e| anyhow::anyhow!("source resolution failed: {e:?}"))?;
    let hat = state.hosts.session_hat(host_id, &source.canonical)?;
    ensure!(
        matches!(hat, Some(hennery_kernel::hats::SessionHat::Decided(_))),
        "ambiguous source hat"
    );
    ensure!(
        state.hosts.session_hat(host_id, &root)? == hat,
        "workspace hat mismatch"
    );
    // From here the worktree is taken (`preparing`): the one statement
    // checks that it is still as read above and that no session works in
    // it, so a preparation or removal cannot run alongside the host's
    // inspection. It is given back as it was if the adoption fails, and
    // made ready only if it is still held.
    ensure!(
        state.store.conn().execute(
            ADOPT_CLAIM_SQL,
            params![state.store.owner_id(), workspace_id, host_id, workspace_state],
        )? == 1,
        "the worktree was taken meanwhile"
    );
    let inspected: anyhow::Result<String> = async {
        let request = uuid::Uuid::now_v7().to_string();
        let answer = state
            .hub
            .probe(
                host_id,
                &request,
                CollectorFrame::Workspace {
                    request_id: request.clone(),
                    operation: operator_workspace_operation(
                        serde_json::json!({"kind":"inspect","id":workspace_id,"source":repository}),
                        state
                            .hub
                            .has_capability(host_id, hennery_proto::frames::Capability::OperatorWorkspaces),
                    ),
                },
                std::time::Duration::from_secs(15),
            )
            .await
            .map_err(|e| anyhow::anyhow!("workspace delivery: {e:?}"))?;
        let HostFrame::WorkspaceResult { result, .. } = answer else {
            anyhow::bail!("invalid workspace response")
        };
        ensure!(
            result["root"].as_str() == Some(root.as_str())
                && result["request"]["source"].as_str() == Some(source.canonical.as_str()),
            "the worktree was made from another folder"
        );
        Ok(result["cwd"].as_str().unwrap_or(&root).to_owned())
    }
    .await;
    let next = if inspected.is_ok() {
        "ready"
    } else {
        workspace_state.as_str()
    };
    let written = state
        .store
        .conn()
        .execute(PREPARE_RESULT_SQL, params![state.store.owner_id(), workspace_id, next])?;
    let cwd = inspected?;
    ensure!(written == 1, "the worktree was taken meanwhile");
    Ok(cwd)
}

/// `POST /api/workspaces/{id}/prepare`: run the preparation again on a kept
/// worktree whose preparation failed and that no session works in. Success
/// makes it ready to start in; failure keeps it, with the command's output
/// in the 409. The worktree is `preparing` meanwhile, so nothing else takes
/// it, and the outcome is written only if it still is.
pub(crate) async fn prepare(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
    axum::Extension(auth): axum::Extension<hennery_kernel::operator::Authenticated>,
    ApiJson(profile): ApiJson<PreparationProfile>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    use hennery_proto::frames::{CollectorFrame, HostFrame};
    if profile.command.is_some() && !auth.stepped_up(hennery_kernel::secret::unix_now()) {
        return hennery_kernel::auth::step_up_required();
    }
    let result: Result<serde_json::Value> = async {
        ensure!(
            profile.files.len() <= 64 && profile.command.as_ref().is_none_or(|s| s.len() <= 8192),
            "profile too large"
        );
        let (host, repository, root, branch): (String, String, String, String) = state.store.conn().query_row(
            "SELECT host_id,repository,root,branch FROM session_workspaces WHERE owner_id = ?1 AND id = ?2",
            params![state.store.owner_id(), id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        give_up_stale_preparations(&state.store)?;
        if let Some(reason) = unavailable_for_preparation(&state.store, &id, "failed")? {
            anyhow::bail!("{reason}");
        }
        ensure!(state.hub.is_ready(&host), "host offline");
        ensure!(
            state
                .hub
                .has_capability(&host, hennery_proto::frames::Capability::WorkspacePrepare),
            "the host needs an update before a preparation can run again"
        );
        // The worktree's hat must be settled: the rules may have changed
        // since it was made.
        ensure!(
            matches!(
                state.hosts.session_hat(&host, &root)?,
                Some(hennery_kernel::hats::SessionHat::Decided(_))
            ),
            "the worktree's hat is in doubt"
        );
        if state
            .store
            .conn()
            .execute(PREPARE_CLAIM_SQL, params![state.store.owner_id(), id])?
            != 1
        {
            anyhow::bail!(
                "{}",
                unavailable_for_preparation(&state.store, &id, "failed")?
                    .unwrap_or_else(|| "the worktree was taken meanwhile".to_owned())
            );
        }
        let request = uuid::Uuid::now_v7().to_string();
        let answer = state
            .hub
            .probe(
                &host,
                &request,
                CollectorFrame::Workspace {
                    request_id: request.clone(),
                    operation: operator_workspace_operation(
                        serde_json::json!({"kind":"prepare","id":id,"source":repository,"files":profile.files,"command":profile.command}),
                        state
                            .hub
                            .has_capability(&host, hennery_proto::frames::Capability::OperatorWorkspaces),
                    ),
                },
                std::time::Duration::from_secs(120),
            )
            .await;
        let Some(next) = preparation_outcome(&answer) else {
            // The host may still be running the command: the worktree stays
            // taken, so that nothing runs in it meanwhile, until the cleanup
            // gives the preparation up.
            anyhow::bail!(
                "the host did not answer, so the outcome is unknown: the preparation may still be running there. The worktree can be tried again in about {}",
                minutes(until_given_up(&state.store, &id)?)
            );
        };
        let written = state
            .store
            .conn()
            .execute(PREPARE_RESULT_SQL, params![state.store.owner_id(), id, next])?;
        let result = match answer {
            Ok(HostFrame::WorkspaceResult { result, .. }) => result,
            Ok(_) => anyhow::bail!("invalid workspace response"),
            Err(e) => anyhow::bail!("workspace delivery: {e:?}"),
        };
        ensure!(written == 1, "the worktree was taken meanwhile");
        if let Some(message) = result["error"].as_str() {
            return Err(preparation_failure(&id, &root, &branch, profile.command, &result, message));
        }
        Ok(serde_json::json!({"prepared":true,"cwd":result["cwd"]}))
    }
    .await;
    match result {
        Ok(value) => axum::Json(value).into_response(),
        Err(err) => crate::api::workspace_refusal(err),
    }
}

/// What a preparation's answer makes of its worktree: the state to write
/// now, or `None` while the host may still be running the command (its
/// connection dropped, or the wait ran out) and nothing may touch the
/// worktree until the cleanup gives the preparation up. A host that
/// refused, or a request that never went out, fails it at once.
fn preparation_outcome(
    answer: &Result<hennery_proto::frames::HostFrame, crate::hub::RequestError>,
) -> Option<&'static str> {
    match answer {
        Ok(hennery_proto::frames::HostFrame::WorkspaceResult { result, .. }) if result["error"].is_null() => {
            Some("ready")
        }
        Ok(_) => Some("failed"),
        Err(crate::hub::RequestError::DeliveryUnknown) => None,
        Err(_) => Some("failed"),
    }
}

/// Give up the preparations the collector lost sight of (`PREPARING_STALE_SQL`).
/// The cleanup runs this on its tick; a preparation or removal runs it first,
/// so that a worktree whose time is up can be taken at once.
fn give_up_stale_preparations(store: &Store) -> Result<usize> {
    Ok(store
        .conn()
        .execute(PREPARING_STALE_SQL, params![store.owner_id(), PREPARING_STALE_SECS])?)
}

/// Seconds until the cleanup gives up the preparation of worktree `id`.
fn until_given_up(store: &Store, id: &str) -> Result<i64> {
    let taken_at: i64 = store.conn().query_row(
        "SELECT COALESCE(last_attempt,0) FROM session_workspaces WHERE owner_id = ?1 AND id = ?2",
        params![store.owner_id(), id],
        |r| r.get(0),
    )?;
    Ok(taken_at + PREPARING_STALE_SECS - hennery_kernel::secret::unix_now())
}

/// `secs` as whole minutes, rounded up and never below one.
fn minutes(secs: i64) -> String {
    match (secs.max(1) + 59) / 60 {
        1 => "1 minute".to_owned(),
        n => format!("{n} minutes"),
    }
}

/// Why a kept worktree cannot be prepared or removed now, if it cannot:
/// a session works in it, or its state is not among `wanted`.
fn unavailable_for_preparation(store: &Store, id: &str, wanted: &str) -> Result<Option<String>> {
    let (workspace_state, users): (String, i64) = store.conn().query_row(
        "SELECT w.state,(SELECT count(*) FROM session_workspace_members m WHERE m.owner_id=w.owner_id AND m.workspace_id=w.id)
         FROM session_workspaces w WHERE w.owner_id = ?1 AND w.id = ?2",
        params![store.owner_id(), id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok(match (workspace_state.as_str(), users) {
        (_, users) if users > 0 => Some("the worktree is in use".to_owned()),
        (current, _) if wanted.split(',').any(|w| w == current) => None,
        ("ready", _) => Some("the worktree is not waiting for preparation".to_owned()),
        ("preparing", _) => Some(format!(
            "the worktree is being prepared; if the host does not answer, it can be tried again in about {}",
            minutes(until_given_up(store, id)?)
        )),
        ("cleanup_running", _) => Some("the worktree is being removed".to_owned()),
        _ => Some("the worktree is not available any more".to_owned()),
    })
}

impl Store {
    pub fn archive_workspace_session(&self, id: &str) -> Result<Option<hennery_proto::rest::EventDto>> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let changed = tx.execute("UPDATE sessions SET archive_requested=1 WHERE owner_id = ?1 AND id = ?2
            AND lifecycle='closed' AND NOT EXISTS(SELECT 1 FROM purged_hats WHERE owner_id = ?1 AND hat_id=sessions.hat_id)",params![self.owner_id(),id])?;
        if changed == 0 {
            return Ok(None);
        }
        let event = crate::store::archive_closed_in(&tx, self.owner_id(), id)?;
        tx.commit()?;
        Ok(event)
    }
}

pub(crate) async fn archive(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> axum::response::Response {
    archive_authorized(state, id, None).await
}

pub(crate) async fn archive_authorized(
    state: crate::AppState,
    id: String,
    external: Option<crate::external_control::Command>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let result = (|| -> Result<Option<hennery_proto::rest::EventDto>> {
        let mut conn = state.store.conn();
        let tx = conn.transaction()?;
        if let Some(command) = external.as_ref() {
            state.store.external_guard_in(&tx, command, None)?;
        }
        let lifecycle: Option<String> = tx.query_row("SELECT lifecycle FROM sessions WHERE owner_id = ?1 AND id=?2 AND lifecycle<>'deleted' AND NOT EXISTS(SELECT 1 FROM purged_hats WHERE owner_id = ?1 AND hat_id=sessions.hat_id)", params![state.store.owner_id(),id], |r| r.get(0)).optional()?;
        ensure!(
            matches!(lifecycle.as_deref(), Some("closed" | "archived")),
            "Only a closed session can be archived"
        );
        let event = if lifecycle.as_deref() == Some("closed") {
            tx.execute(
                "UPDATE sessions SET archive_requested=1 WHERE owner_id = ?1 AND id=?2",
                params![state.store.owner_id(), id],
            )?;
            let event = crate::store::archive_closed_in(&tx, state.store.owner_id(), &id)?;
            if let (Some(command), Some(event)) = (external.as_ref(), event.as_ref()) {
                state.store.external_intent_in(&tx, command, event.event_id)?;
            }
            event
        } else {
            let mut proof = None;
            if let Some(command) = external.as_ref() {
                let event: Option<i64> = tx.query_row("SELECT MAX(event_id) FROM events WHERE owner_id = ?1 AND session_id=?2 AND kind='session_archived'", params![state.store.owner_id(),id], |r|r.get(0))?;
                let event_id = if let Some(event) = event {
                    event
                } else {
                    let event = crate::store::collector_event(
                        &tx,
                        state.store.owner_id(),
                        &id,
                        "session_archived",
                        serde_json::json!({}),
                        &crate::store::now(),
                    )?;
                    let event_id = event.event_id;
                    proof = Some(event);
                    event_id
                };
                state.store.external_intent_in(&tx, command, event_id)?;
            }
            proof
        };
        tx.commit()?;
        Ok(event)
    })();
    match result {
        Ok(event) => {
            if let Some(event) = event {
                state.hub.publish(event);
            }
            axum::Json(serde_json::json!({"lifecycle":"archived"})).into_response()
        }
        Err(err) if err.to_string() == "Only a closed session can be archived" => crate::api::error(
            axum::http::StatusCode::CONFLICT,
            "not_closed",
            "Only a closed session can be archived",
        ),
        Err(err) => crate::api::internal(err),
    }
}

pub fn after_startup(state: &crate::AppState) {
    let state = state.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(15));
        loop {
            tokio::select! {biased; ()=state.shutdown.cancelled()=>break,_=tick.tick()=>{}}
            if let Err(err) = cleanup_page(&state).await {
                tracing::warn!(error=%err,"workspace cleanup deferred");
            }
        }
    });
}

pub async fn cleanup_page(state: &crate::AppState) -> Result<()> {
    let _cleanup_guard = CLEANUP_OPERATIONS.lock().await;
    give_up_stale_preparations(&state.store)?;
    recover_provisioning(state).await?;
    use hennery_proto::frames::{CollectorFrame, HostFrame};
    let jobs: Vec<(String, String, String, String)> = {
        let conn = state.store.conn();
        // A host-confirmed refusal usually requires local files to change.
        // A lost reply still needs prompt reconciliation of the cleanup fence.
        let mut stmt = conn.prepare(CLEANUP_JOBS_SQL)?;
        stmt.query_map(params![state.store.owner_id(), BLOCKED_CLEANUP_RETRY_SECS], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<rusqlite::Result<_>>()?
    };
    for (id, host, repository, root) in jobs {
        state.store.conn().execute(
            "UPDATE session_workspaces SET last_attempt=unixepoch() WHERE owner_id = ?1 AND id = ?2",
            params![state.store.owner_id(), id],
        )?;
        if !state.hub.is_ready(&host) || !state.store.claim_workspace_cleanup(&id)? {
            continue;
        }
        let request_id = uuid::Uuid::now_v7().to_string();
        let reply = state
            .hub
            .probe(
                &host,
                &request_id,
                CollectorFrame::Workspace {
                    request_id: request_id.clone(),
                    operation: serde_json::json!({"kind":"cleanup","id":id,"repository":repository,"root":root}),
                },
                std::time::Duration::from_secs(30),
            )
            .await;
        let removed = matches!(reply,Ok(HostFrame::WorkspaceResult {ref result,..}) if result["removed"]==true);
        // An uncertain response does not prove that host deletion stopped.
        // Keep admission fenced until an idempotent retry receives a reply.
        if !matches!(reply, Ok(HostFrame::WorkspaceResult { .. })) {
            continue;
        }
        state.store.conn().execute(
            "UPDATE session_workspaces SET state = ?3, last_attempt=unixepoch() WHERE owner_id = ?1 AND id = ?2 AND state='cleanup_running'",
            params![state.store.owner_id(), id, if removed { "removed" } else { "blocked" }],
        )?;
    }
    Ok(())
}

pub(crate) async fn detail(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    use rusqlite::OptionalExtension;
    let result=state.store.conn().query_row("SELECT w.root,w.branch,w.base_commit,w.state,
        (SELECT count(*) FROM session_workspace_members m WHERE m.owner_id=w.owner_id AND m.workspace_id=w.id)
        FROM sessions s JOIN session_workspaces w ON w.owner_id=s.owner_id AND w.id=s.managed_workspace_id
        WHERE s.owner_id = ?1 AND s.id = ?2 AND s.lifecycle<>'deleted'
        AND NOT EXISTS(SELECT 1 FROM purged_hats WHERE owner_id=s.owner_id AND hat_id=s.hat_id)",params![state.store.owner_id(),id],|r|Ok(serde_json::json!({
            "root":r.get::<_,String>(0)?,"branch":r.get::<_,String>(1)?,"base_commit":r.get::<_,String>(2)?,"state":r.get::<_,String>(3)?,"users":r.get::<_,i64>(4)?
        }))).optional();
    match result {
        Ok(value) => axum::Json(value).into_response(),
        Err(_) => (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "Could not read workspace",
        )
            .into_response(),
    }
}

async fn recover_provisioning(state: &crate::AppState) -> Result<()> {
    use hennery_proto::frames::{CollectorFrame, HostFrame};
    let jobs: Vec<(String, String, String)> = {
        let conn = state.store.conn();
        let mut stmt=conn.prepare("SELECT id,host_id,source FROM workspace_provisioning WHERE owner_id = ?1 AND created_at<unixepoch()-180 ORDER BY last_attempt,id LIMIT 16")?;
        stmt.query_map([state.store.owner_id()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?
    };
    for (id, host, source) in jobs {
        state.store.conn().execute(
            "UPDATE workspace_provisioning SET last_attempt=unixepoch() WHERE owner_id = ?1 AND id = ?2",
            params![state.store.owner_id(), id],
        )?;
        if !state.hub.is_ready(&host) {
            continue;
        }
        let request = uuid::Uuid::now_v7().to_string();
        let reply = state
            .hub
            .probe(
                &host,
                &request,
                CollectorFrame::Workspace {
                    request_id: request.clone(),
                    operation: serde_json::json!({"kind":"inspect","id":id,"source":source}),
                },
                std::time::Duration::from_secs(30),
            )
            .await;
        if let Ok(HostFrame::WorkspaceResult { result, .. }) = reply
            && let (Some(root), Some(repository), Some(branch), Some(base_commit)) = (
                result["root"].as_str(),
                result["repository"].as_str(),
                result["branch"].as_str(),
                result["base_commit"].as_str(),
            )
        {
            state.store.register_workspace(WorkspaceRegistration {
                profile_source: &workspace_profile_key(&state.store, &host, &source)?,
                id: &id,
                host_id: &host,
                root,
                repository,
                branch,
                base_commit,
            })?;
            state.store.conn().execute(
                "DELETE FROM workspace_provisioning WHERE owner_id = ?1 AND id = ?2",
                params![state.store.owner_id(), id],
            )?;
        }
    }
    state.store.conn().execute(UNUSED_READY_SQL, [state.store.owner_id()])?;
    Ok(())
}

#[derive(serde::Deserialize)]
pub(crate) struct ProfileSource {
    host_id: Option<String>,
    cwd: Option<String>,
    session_id: Option<String>,
}
#[derive(serde::Serialize, serde::Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub(crate) struct PreparationProfile {
    files: Vec<String>,
    command: Option<String>,
}
async fn profile_source(state: &crate::AppState, source: ProfileSource) -> Result<(String, String)> {
    let (host, cwd) = if let Some(id) = source.session_id {
        let session = state
            .store
            .find_session(&id)?
            .ok_or_else(|| anyhow::anyhow!("session unavailable"))?;
        (session.host_id, session.cwd)
    } else {
        (
            source.host_id.ok_or_else(|| anyhow::anyhow!("host missing"))?,
            source.cwd.ok_or_else(|| anyhow::anyhow!("cwd missing"))?,
        )
    };
    let path = crate::resolve::resolve_on_host(state, &host, &cwd)
        .await
        .map_err(|error| anyhow::anyhow!("source resolution failed: {error:?}"))?;
    ensure!(path.is_dir, "source is not a directory");
    Ok((host, path.canonical))
}
pub(crate) async fn read_profile(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
    axum::extract::Query(source): axum::extract::Query<ProfileSource>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let result: Result<PreparationProfile> = async {
        use rusqlite::OptionalExtension;
        let (host, cwd) = profile_source(&state, source).await?;
        let row: Option<(String, Option<String>)> = state
            .store
            .conn()
            .query_row(
                "SELECT files,command FROM workspace_profiles WHERE owner_id = ?1 AND host_id = ?2 AND source = ?3",
                params![state.store.owner_id(), host, cwd],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(match row {
            Some((files, command)) => PreparationProfile {
                files: serde_json::from_str(&files)?,
                command,
            },
            None => PreparationProfile::default(),
        })
    }
    .await;
    match result {
        Ok(profile) => axum::Json(profile).into_response(),
        Err(_) => (axum::http::StatusCode::CONFLICT, "Preparation profile unavailable").into_response(),
    }
}
pub(crate) async fn save_profile(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
    axum::extract::Query(source): axum::extract::Query<ProfileSource>,
    ApiJson(profile): ApiJson<PreparationProfile>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let result: Result<()> = async {
        ensure!(
            profile.files.len() <= 64 && profile.command.as_ref().is_none_or(|s| s.len() <= 8192),
            "profile too large"
        );
        let (host, cwd) = profile_source(&state, source).await?;
        state.store.conn().execute(
            "INSERT INTO workspace_profiles(owner_id,host_id,source,files,command) VALUES(?1,?2,?3,?4,?5)
            ON CONFLICT(owner_id,host_id,source) DO UPDATE SET files=excluded.files,command=excluded.command",
            params![
                state.store.owner_id(),
                host,
                cwd,
                serde_json::to_string(&profile.files)?,
                profile.command
            ],
        )?;
        Ok(())
    }
    .await;
    match result {
        Ok(()) => axum::Json(serde_json::json!({"saved":true})).into_response(),
        Err(_) => (axum::http::StatusCode::CONFLICT, "Could not save preparation profile").into_response(),
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct PreviewRequest {
    #[serde(flatten)]
    source: ProfileSource,
    base: String,
}
pub(crate) async fn preview(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
    ApiJson(request): ApiJson<PreviewRequest>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    use hennery_proto::frames::{CollectorFrame, HostFrame};
    let result: Result<serde_json::Value> = async {
        let (host, cwd) = profile_source(&state, request.source).await?;
        let id = uuid::Uuid::now_v7().to_string();
        let answer = state
            .hub
            .probe(
                &host,
                &id,
                CollectorFrame::Workspace {
                    request_id: id.clone(),
                    operation: operator_workspace_operation(
                        serde_json::json!({"kind":"preview","id":id,"source":cwd,"base":request.base}),
                        state
                            .hub
                            .has_capability(&host, hennery_proto::frames::Capability::OperatorWorkspaces),
                    ),
                },
                std::time::Duration::from_secs(15),
            )
            .await
            .map_err(|error| anyhow::anyhow!("host preview request failed: {error:?}"))?;
        let HostFrame::WorkspaceResult { result, .. } = answer else {
            anyhow::bail!("invalid preview")
        };
        if let Some(error) = result["error"].as_str() {
            anyhow::bail!("Host could not resolve base revision: {error}");
        }
        ensure!(
            result["base_commit"].is_string(),
            "Host returned no base commit; update the host and retry"
        );
        Ok(result)
    }
    .await;
    match result {
        Ok(value) => axum::Json(value).into_response(),
        Err(error) => {
            tracing::warn!(error = %error, "workspace revision preview failed");
            (
                axum::http::StatusCode::CONFLICT,
                axum::Json(serde_json::json!({
                    "code": "workspace_preview_failed", "message": error.to_string()
                })),
            )
                .into_response()
        }
    }
}

pub(crate) async fn inventory(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let result: Result<Vec<serde_json::Value>> = (|| {
        let conn = state.store.conn();
        let mut stmt=conn.prepare("SELECT w.id,w.root,w.branch,w.state,(SELECT count(*) FROM session_workspace_members m WHERE m.owner_id=w.owner_id AND m.workspace_id=w.id) FROM session_workspaces w WHERE w.owner_id = ?1 AND w.state<>'removed' ORDER BY created_at DESC LIMIT 100")?;
        Ok(stmt.query_map([state.store.owner_id()],|r|Ok(serde_json::json!({"id":r.get::<_,String>(0)?,"root":r.get::<_,String>(1)?,"branch":r.get::<_,String>(2)?,"state":r.get::<_,String>(3)?,"users":r.get::<_,i64>(4)?})))?.collect::<rusqlite::Result<_>>()?)
    })();
    match result {
        Ok(value) => axum::Json(value).into_response(),
        Err(_) => (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "Workspace inventory unavailable",
        )
            .into_response(),
    }
}

fn workspace_profile_key(store: &Store, host: &str, cwd: &str) -> Result<String> {
    use rusqlite::OptionalExtension;
    Ok(store.conn().query_row("SELECT profile_source FROM session_workspaces WHERE owner_id = ?1 AND host_id = ?2
        AND profile_source<>'' AND (root = ?3 OR substr(?3,1,length(root)+1)=root||'/') ORDER BY length(root) DESC LIMIT 1",params![store.owner_id(),host,cwd],|r|r.get::<_,String>(0)).optional()?.unwrap_or_else(||cwd.to_owned()))
}

/// `POST /api/workspaces/{id}/discard`: remove a kept worktree, files and
/// all, behind a step-up. One that is blocked (its cleanup found changes) or
/// whose preparation failed, that no session works in.
pub(crate) async fn discard(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    use hennery_proto::frames::{CollectorFrame, HostFrame};
    let result: Result<()> = async {
        let _cleanup_guard = CLEANUP_OPERATIONS.lock().await;
        let (host, repository, root, before): (String, String, String, String) = state.store.conn().query_row(
            "SELECT host_id,repository,root,state FROM session_workspaces WHERE owner_id = ?1 AND id = ?2",
            params![state.store.owner_id(), id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        give_up_stale_preparations(&state.store)?;
        if let Some(reason) = unavailable_for_preparation(&state.store, &id, "blocked,failed")? {
            anyhow::bail!("{reason}");
        }
        ensure!(state.hub.is_ready(&host), "host offline");
        ensure!(
            state
                .store
                .conn()
                .execute(DISCARD_CLAIM_SQL, params![state.store.owner_id(), id])?
                == 1,
            "{}",
            unavailable_for_preparation(&state.store, &id, "blocked,failed")?
                .unwrap_or_else(|| "the worktree was taken meanwhile".to_owned())
        );
        let request = uuid::Uuid::now_v7().to_string();
        let answer = state
            .hub
            .probe(
                &host,
                &request,
                CollectorFrame::Workspace {
                    request_id: request.clone(),
                    operation: serde_json::json!({"kind":"cleanup","id":id,"repository":repository,"root":root,"discard":true}),
                },
                std::time::Duration::from_secs(30),
            )
            .await;
        match answer {
            Ok(HostFrame::WorkspaceResult { result, .. }) => {
                let removed = result["removed"] == true;
                // Removed, or given back as it was: only while still held.
                let written = state.store.conn().execute(
                    "UPDATE session_workspaces SET state = ?3 WHERE owner_id = ?1 AND id = ?2 AND state='cleanup_running'",
                    params![state.store.owner_id(), id, if removed { "removed" } else { before.as_str() }],
                )?;
                ensure!(removed, "host refused removal");
                ensure!(written == 1, "the worktree was taken meanwhile");
            }
            _ => anyhow::bail!("removal confirmation pending; admission remains fenced"),
        }
        Ok(())
    }
    .await;
    match result {
        Ok(()) => axum::Json(serde_json::json!({"removed":true})).into_response(),
        Err(err) => (axum::http::StatusCode::CONFLICT, err.to_string()).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BLOCKED_CLEANUP_RETRY_SECS, CLEANUP_JOBS_SQL, DISCARD_CLAIM_SQL, PREPARE_CLAIM_SQL, PREPARE_RESULT_SQL,
        PREPARING_STALE_SECS, PREPARING_STALE_SQL, UNUSED_READY_SQL,
    };
    use rusqlite::{Connection, params};

    #[test]
    fn a_worktree_made_ready_again_gets_its_ten_minutes_before_it_is_reclaimed() {
        let db = database();
        db.execute_batch(
            "DELETE FROM session_workspace_members;
            UPDATE session_workspaces SET state='ready',created_at=unixepoch()-700,last_attempt=0 WHERE id='workspace';
            INSERT INTO session_workspaces(owner_id,host_id,id,root,repository,branch,base_commit,state,created_at,last_attempt)
            VALUES('owner','host','adopted','/repo/adopted','/repo','adopted','abc','ready',unixepoch()-700,unixepoch()),
                  ('owner','host','fresh','/repo/fresh','/repo','fresh','abc','ready',unixepoch(),0);",
        )
        .unwrap();
        assert_eq!(db.execute(UNUSED_READY_SQL, params!["owner"]).unwrap(), 1);
        let state_of = |id: &str| -> String {
            db.query_row("SELECT state FROM session_workspaces WHERE id = ?1", [id], |r| r.get(0))
                .unwrap()
        };
        // Old and untouched: reclaimed. Old but just adopted or prepared
        // (its `last_attempt` is now), or fresh: kept for its start.
        assert_eq!(state_of("workspace"), "cleanup_pending");
        assert_eq!(state_of("adopted"), "ready");
        assert_eq!(state_of("fresh"), "ready");
    }

    #[test]
    fn a_silent_host_leaves_the_worktree_taken_and_an_answer_or_a_refusal_settles_it() {
        use crate::hub::RequestError;
        use hennery_proto::frames::HostFrame;
        let answered = |result: serde_json::Value| -> Result<HostFrame, RequestError> {
            Ok(HostFrame::WorkspaceResult {
                request_id: "r".into(),
                result,
            })
        };
        assert_eq!(
            super::preparation_outcome(&answered(serde_json::json!({"cwd":"/repo/kept"}))),
            Some("ready")
        );
        assert_eq!(
            super::preparation_outcome(&answered(serde_json::json!({"error":"npm failed","exit_code":1}))),
            Some("failed")
        );
        // Not a workspace answer: the host is done with the request anyway.
        assert_eq!(
            super::preparation_outcome(&Ok(HostFrame::ResendComplete)),
            Some("failed")
        );
        // The connection dropped or the wait ran out: the command may still
        // be running on the host, so nothing is written yet.
        assert_eq!(super::preparation_outcome(&Err(RequestError::DeliveryUnknown)), None);
        for refused in [
            RequestError::NotConnected,
            RequestError::Rejected {
                code: "unsupported".into(),
                message: "no".into(),
            },
            RequestError::Unsupported,
            RequestError::Busy,
        ] {
            assert_eq!(super::preparation_outcome(&Err(refused)), Some("failed"));
        }
        assert_eq!(super::minutes(0), "1 minute");
        assert_eq!(super::minutes(61), "2 minutes");
        assert_eq!(super::minutes(PREPARING_STALE_SECS), "5 minutes");
    }

    #[test]
    fn a_stale_preparation_is_given_up_once_its_time_is_over() {
        let db = database();
        db.execute_batch(
            "UPDATE session_workspaces SET state='preparing',last_attempt=unixepoch() WHERE id='workspace';
            INSERT INTO session_workspaces(owner_id,host_id,id,root,repository,branch,base_commit,state,last_attempt)
            VALUES('owner','host','stale','/repo/stale','/repo','stale','abc','preparing',unixepoch()-301),
                  ('owner','host','ready','/repo/ready','/repo','ready','abc','ready',0);",
        )
        .unwrap();
        assert_eq!(
            db.execute(PREPARING_STALE_SQL, params!["owner", PREPARING_STALE_SECS])
                .unwrap(),
            1
        );
        let state_of = |id: &str| -> String {
            db.query_row("SELECT state FROM session_workspaces WHERE id = ?1", [id], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(
            (state_of("stale"), state_of("workspace"), state_of("ready")),
            ("failed".to_owned(), "preparing".to_owned(), "ready".to_owned())
        );
    }

    #[test]
    fn workspace_authority_metadata_preserves_legacy_wire_format() {
        let operation = serde_json::json!({"kind":"create","id":"test","source":"/repo","base":"HEAD"});
        assert_eq!(super::operator_workspace_operation(operation.clone(), false), operation);
        let authorized = super::operator_workspace_operation(operation.clone(), true);
        assert_eq!(authorized["operator_initiated"], true);
        let mut original = authorized;
        original.as_object_mut().unwrap().remove("operator_initiated");
        assert_eq!(original, operation);
    }

    #[test]
    fn cleanup_defers_recent_refusals_but_reconciles_uncertain_jobs() {
        let db = database();
        db.execute_batch(
            "DELETE FROM session_workspace_members;
            UPDATE session_workspaces SET state='blocked',last_attempt=unixepoch() WHERE id='workspace';
            INSERT INTO session_workspaces
                (owner_id,host_id,id,root,repository,branch,base_commit,state,last_attempt)
            VALUES
                ('owner','host','new','/repo/new','/repo','new','abc','cleanup_pending',0),
                ('owner','host','uncertain','/repo/uncertain','/repo','uncertain','abc','cleanup_running',unixepoch());",
        )
        .unwrap();
        let jobs = || {
            db.prepare(CLEANUP_JOBS_SQL)
                .unwrap()
                .query_map(params!["owner", BLOCKED_CLEANUP_RETRY_SECS], |r| r.get::<_, String>(0))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap()
        };
        assert_eq!(jobs(), ["new", "uncertain"]);
        db.execute(
            "UPDATE session_workspaces SET last_attempt=unixepoch()-?1 WHERE id='workspace'",
            [BLOCKED_CLEANUP_RETRY_SECS],
        )
        .unwrap();
        assert_eq!(jobs(), ["new", "workspace", "uncertain"]);
    }

    #[test]
    fn a_preparation_takes_only_an_unused_failed_worktree_and_writes_only_while_it_holds_it() {
        let db = database();
        let claim = |id: &str| db.execute(PREPARE_CLAIM_SQL, params!["owner", id]).unwrap();
        let state_of = |id: &str| -> String {
            db.query_row("SELECT state FROM session_workspaces WHERE id = ?1", [id], |r| r.get(0))
                .unwrap()
        };
        // Ready, with sessions in it: nothing to prepare.
        assert_eq!(claim("workspace"), 0);
        db.execute_batch(
            "UPDATE session_workspaces SET state='failed' WHERE id='workspace';
            INSERT INTO session_workspaces(owner_id,host_id,id,root,repository,branch,base_commit,state)
            VALUES('owner','host','kept','/repo/kept','/repo','kept','abc','failed');",
        )
        .unwrap();
        // Failed, but a session works in it.
        assert_eq!(claim("workspace"), 0);
        assert_eq!(claim("kept"), 1);
        assert_eq!(state_of("kept"), "preparing");
        // Taken: not again, not for removal, not by the cleanup job.
        assert_eq!(claim("kept"), 0);
        assert_eq!(db.execute(DISCARD_CLAIM_SQL, params!["owner", "kept"]).unwrap(), 0);
        assert_eq!(
            db.prepare(CLEANUP_JOBS_SQL)
                .unwrap()
                .query_map(params!["owner", BLOCKED_CLEANUP_RETRY_SECS], |r| r.get::<_, String>(0))
                .unwrap()
                .count(),
            0
        );
        // The outcome is written while it holds the worktree, and not after
        // something else took it.
        assert_eq!(
            db.execute(PREPARE_RESULT_SQL, params!["owner", "kept", "ready"])
                .unwrap(),
            1
        );
        assert_eq!(state_of("kept"), "ready");
        db.execute("UPDATE session_workspaces SET state='failed' WHERE id='kept'", [])
            .unwrap();
        assert_eq!(claim("kept"), 1);
        db.execute(
            "UPDATE session_workspaces SET state='cleanup_pending' WHERE id='kept'",
            [],
        )
        .unwrap();
        assert_eq!(
            db.execute(PREPARE_RESULT_SQL, params!["owner", "kept", "ready"])
                .unwrap(),
            0
        );
        assert_eq!(state_of("kept"), "cleanup_pending");
        // Removal takes a blocked or failed worktree nobody works in.
        db.execute("UPDATE session_workspaces SET state='failed' WHERE id='kept'", [])
            .unwrap();
        assert_eq!(db.execute(DISCARD_CLAIM_SQL, params!["owner", "kept"]).unwrap(), 1);
        assert_eq!(state_of("kept"), "cleanup_running");
        assert_eq!(db.execute(DISCARD_CLAIM_SQL, params!["owner", "workspace"]).unwrap(), 0);
    }

    #[test]
    fn archived_members_release_but_cannot_resume_and_request_cleanup() {
        let db = database();
        db.execute("UPDATE sessions SET lifecycle='archived' WHERE id='parent'", [])
            .unwrap();
        let state: String = db
            .query_row("SELECT state FROM session_workspaces", [], |r| r.get(0))
            .unwrap();
        assert_eq!(state, "cleanup_pending");
        assert!(
            db.execute("UPDATE sessions SET lifecycle='starting' WHERE id='parent'", [])
                .is_err()
        );
        assert!(
            db.execute("UPDATE session_workspaces SET state='cleanup_running'", [])
                .is_err()
        );
        db.execute("UPDATE sessions SET lifecycle='archived' WHERE id='child'", [])
            .unwrap();
        db.execute("UPDATE session_workspaces SET state='cleanup_running'", [])
            .unwrap();
        db.execute("UPDATE sessions SET lifecycle='deleted' WHERE id='parent'", [])
            .unwrap();
    }

    #[test]
    fn migration_opens_with_the_real_session_schema() {
        let store = crate::store::Store::open_in_memory().unwrap();
        let count: i64 = store
            .conn()
            .query_row("SELECT count(*) FROM session_workspaces", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn registration_acquires_existing_resumable_users() {
        let db = database();
        db.execute_batch(
            "INSERT INTO sessions(id,owner_id,host_id,lifecycle,cwd) VALUES('existing','owner','host','failed','/repo/next/src');
            INSERT INTO session_workspaces(owner_id,host_id,id,root,repository,branch,base_commit)
            VALUES('owner','host','next','/repo/next','/repo','next','def');",
        )
        .unwrap();
        let member: String = db
            .query_row(
                "SELECT session_id FROM session_workspace_members WHERE workspace_id='next'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(member, "existing");
    }

    fn database() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "PRAGMA foreign_keys=ON;
            CREATE TABLE sessions(id TEXT,owner_id TEXT,host_id TEXT,lifecycle TEXT,cwd TEXT,
                UNIQUE(id,owner_id));
            INSERT INTO sessions(id,owner_id,host_id,lifecycle,cwd) VALUES('parent','owner','host','closed','/repo/wt'),
                ('child','owner','host','parked','/repo/wt/sub');",
        )
        .unwrap();
        db.execute_batch(
            "CREATE TABLE delegation_notices(owner_id TEXT,parent_id TEXT,child_id TEXT,state TEXT,reason TEXT);",
        )
        .unwrap();
        db.execute_batch(include_str!("workspaces.sql")).unwrap();
        db.execute_batch(
            "INSERT INTO session_workspaces
            (owner_id,host_id,id,root,repository,branch,base_commit)
            VALUES('owner','host','workspace','/repo/wt','/repo','task','abc');",
        )
        .unwrap();
        db
    }

    #[test]
    fn closed_and_parked_users_block_cleanup_until_both_release() {
        let db = database();
        let cleanup = "UPDATE session_workspaces SET state='cleanup_running'";
        assert!(db.execute(cleanup, []).is_err());
        db.execute("UPDATE sessions SET lifecycle='archived' WHERE id='parent'", [])
            .unwrap();
        assert!(db.execute(cleanup, []).is_err());
        db.execute("UPDATE sessions SET lifecycle='deleted' WHERE id='child'", [])
            .unwrap();
        db.execute(cleanup, []).unwrap();
        assert!(
            db.execute(
                "INSERT INTO session_workspace_members VALUES('owner','workspace','parent')",
                []
            )
            .is_err()
        );
        let count: i64 = db
            .query_row("SELECT count(*) FROM session_workspaces", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1, "deleting the transcript must retain cleanup ownership");
    }

    #[test]
    fn explicit_subdirectory_admission_joins_and_cleanup_refuses_it() {
        let db = database();
        db.execute_batch(
            "DELETE FROM session_workspace_members;
            INSERT INTO sessions(id,owner_id,host_id,lifecycle,cwd) VALUES('reviewer','owner','host','starting','/repo/wt/src');",
        )
        .unwrap();
        let member: String = db
            .query_row("SELECT session_id FROM session_workspace_members", [], |r| r.get(0))
            .unwrap();
        assert_eq!(member, "reviewer");
        assert!(
            db.execute("UPDATE session_workspaces SET state='cleanup_running'", [])
                .is_err()
        );
        db.execute_batch(
            "DELETE FROM session_workspace_members;
            UPDATE session_workspaces SET state='cleanup_running';",
        )
        .unwrap();
        assert!(
            db.execute(
                "INSERT INTO sessions(id,owner_id,host_id,lifecycle,cwd) VALUES('late','owner','host','starting','/repo/wt/src')",
                []
            )
            .is_err()
        );
        let count: i64 = db
            .query_row("SELECT count(*) FROM sessions WHERE id='late'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0, "refused admission must roll back the session insert");
    }

    #[test]
    fn cleanup_fences_new_users_and_other_hosts_cannot_join() {
        let db = database();
        db.execute_batch(
            "DELETE FROM session_workspace_members;
            INSERT INTO sessions(id,owner_id,host_id,lifecycle,cwd) VALUES('new','owner','host','starting','/elsewhere'),
              ('foreign','owner','other-host','active','/elsewhere');",
        )
        .unwrap();
        assert!(
            db.execute(
                "INSERT INTO session_workspace_members VALUES('owner','workspace','foreign')",
                []
            )
            .is_err()
        );
        db.execute("UPDATE session_workspaces SET state='cleanup_running'", [])
            .unwrap();
        assert!(
            db.execute(
                "INSERT INTO session_workspace_members VALUES('owner','workspace','new')",
                []
            )
            .is_err()
        );
    }
}
