//! After a usage limit, the client whose turn it ended continues it itself.
//! The continuation is one more operation of that client in its own ledger, so
//! every check of its grant is made again before anything is sent. It never
//! becomes operator input.
use crate::{
    external_clients::ExternalIdentity,
    external_control::{Command, Receipt},
    external_control_store::{command_row, current_client, ensure_operation_room_in, session_scope},
    prompt_queue::CONTINUE_TEXT,
    store::Store,
};
use anyhow::{Result, ensure};
use hennery_kernel::secret::{sha256_hex, unix_now};
use hennery_proto::rest::{QueuedPrompt, StoredBlock};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::{Value, json};

/// `external_operations.digest` of a continuation; an admitted operation has a
/// hash there. Its `request_key_hash` comes from the turn it continues, which is
/// what makes it the only one of that turn, and is no hash a client can send. It
/// outlives a deleted session, so the turn is only in it as a hash.
const CONTINUATION: &str = "continuation";

fn key(turn: &str) -> String {
    format!("continuation:{}", sha256_hex(turn.as_bytes()))
}

/// Whether the answer to a continuation's resume leaves it waiting: the host is
/// away or busy, or somebody else decides about the session just now.
pub(crate) fn resume_waits(code: &str) -> bool {
    matches!(
        code,
        "host_offline" | "no_answer" | "busy" | "starting" | "active" | "parked" | "presumed_parked"
    )
}

/// Which waiting continuations a change ends.
#[derive(Clone, Copy)]
pub(crate) enum Scope<'a> {
    Item { session: &'a str, id: &'a str },
    Session(&'a str),
    Client(&'a str),
    Hat(&'a str),
}

/// Withdraw the continuations that still wait, keeping `code` for the client.
/// A resume the host refused is a failure, the rest are withdrawals.
/// One already claimed for sending is refused by `ensure_continuation_in`,
/// unless what it needs came back since: switching the hat off is final, so
/// it ends every one that the host does not have.
pub(crate) fn cancel_in(conn: &Connection, owner: &str, scope: Scope<'_>, code: &str) -> Result<usize> {
    let (id, session, client, hat) = match scope {
        Scope::Item { session, id } => (Some(id), Some(session), None, None),
        Scope::Session(session) => (None, Some(session), None, None),
        Scope::Client(client) => (None, None, Some(client), None),
        Scope::Hat(hat) => (None, None, None, Some(hat)),
    };
    let ids = {
        let mut stmt = conn.prepare(
            "SELECT o.id FROM external_operations o WHERE o.owner_id = ?1 AND o.digest=?2
             AND (o.state='queued' OR (?6 IS NOT NULL AND o.state='running' AND o.request_id IS NULL))
             AND (?3 IS NULL OR o.id=?3) AND (?4 IS NULL OR o.session_id=?4) AND (?5 IS NULL OR o.client_id=?5)
             AND (?6 IS NULL OR EXISTS(SELECT 1 FROM sessions s WHERE s.owner_id = ?1 AND s.id=o.session_id AND s.hat_id=?6))",
        )?;
        stmt.query_map(params![owner, CONTINUATION, id, session, client, hat], |r| {
            r.get::<_, String>(0)
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for id in &ids {
        conn.execute(
            "UPDATE external_operations SET state=CASE WHEN ?3='resume_failed' THEN 'failed' ELSE 'cancelled' END,code=?3,args=json_object(),turn_id=NULL,
                 result=json_object('continues',json(json_extract(result,'$.continues'))) WHERE owner_id = ?1 AND id=?2",
            params![owner, id, code],
        )?;
        announce_in(conn, owner, id)?;
    }
    Ok(ids.len())
}

/// A continuation came to or left the queue that the operator sees.
pub(crate) fn announce_in(conn: &Connection, owner: &str, operation: &str) -> Result<()> {
    conn.execute(
        "UPDATE sessions SET prompt_queue_dirty=1 WHERE owner_id = ?1 AND id=(
             SELECT session_id FROM external_operations WHERE owner_id = ?1 AND id=?2 AND digest=?3)",
        params![owner, operation, CONTINUATION],
    )?;
    Ok(())
}

/// Before a client loses its access: with its prompts gone, a schedule they
/// passed over waits for its time again, and open windows hear of it.
pub(crate) fn announce_prompts_in(conn: &Connection, owner: &str, client: &str) -> Result<()> {
    conn.execute(
        "UPDATE sessions SET prompt_queue_dirty=1 WHERE owner_id = ?1 AND id IN (
             SELECT session_id FROM external_operations WHERE owner_id = ?1 AND client_id=?2
             AND tool='session_prompt' AND state='queued')",
        params![owner, client],
    )?;
    Ok(())
}

/// `continues` as a client reads it: the time once, in words.
pub(crate) fn public(result: &mut Value) {
    if let Some(continues) = result.get_mut("continues").and_then(Value::as_object_mut) {
        continues.remove("at_ms");
    }
}

impl Store {
    pub(crate) fn is_external_continuation(&self, command: &Command) -> Result<bool> {
        self.is_external_continuation_in(&self.conn(), command)
    }

    pub(crate) fn is_external_continuation_in(&self, conn: &Connection, command: &Command) -> Result<bool> {
        Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM external_operations WHERE owner_id = ?1 AND id=?2 AND digest=?3)",
            params![self.owner_id(), command.operation_id, CONTINUATION],
            |r| r.get(0),
        )?)
    }

    /// The turns that continuations of `hat` opened and the host does not have.
    /// Removed with the switch: once `cancel_in` ended them, nothing else says
    /// after a crash that the prompt was never sent. Gives the images to remove.
    pub(crate) fn abandon_unsent_continuations_in(&self, tx: &Transaction<'_>, hat: &str) -> Result<Vec<String>> {
        let turns = {
            let mut stmt = tx.prepare(
                "SELECT o.session_id,o.turn_id FROM external_operations o JOIN sessions s ON s.owner_id = ?1 AND s.id=o.session_id
                 WHERE o.owner_id = ?1 AND o.digest=?2 AND s.hat_id=?3
                 AND o.state='running' AND o.request_id IS NULL AND o.turn_id IS NOT NULL",
            )?;
            stmt.query_map(params![self.owner_id(), CONTINUATION, hat], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut dropped = Vec::new();
        for (session, turn) in turns {
            dropped.extend(self.abandon_turn_in(tx, &session, &turn)?);
        }
        Ok(dropped)
    }

    /// A continuation's resume that the host never had leaves the session as it
    /// was, parked, and the continuation waiting. `false` for anything else.
    pub(crate) fn unsent_continuation_resume(&self, command: &Command) -> Result<bool> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if !self.is_external_continuation_in(&tx, command)? {
            return Ok(false);
        }
        let parked = tx.execute(
            "UPDATE sessions SET lifecycle='parked',activity=NULL,failure_reason=NULL
             WHERE owner_id = ?1 AND id=?2 AND lifecycle='starting' AND external_attach_operation=?3",
            params![self.owner_id(), command.session_id, command.operation_id],
        )?;
        tx.execute(
            "UPDATE external_operations SET request_id=NULL WHERE owner_id = ?1 AND id=?2 AND state='queued'",
            params![self.owner_id(), command.operation_id],
        )?;
        let mcp = self.mcp();
        let cut = if parked == 1 {
            mcp.revoke_in(&tx, &command.session_id)?
        } else {
            Default::default()
        };
        crate::store::commit_then_cut(tx, mcp.as_ref(), cut)?;
        Ok(true)
    }

    /// The client's grant decides at the limit too, but nothing rests on that:
    /// `ensure_continuation_in` and the guard of every prompt decide at the reset.
    pub(crate) fn schedule_external_continuation_in(
        &self,
        tx: &Transaction<'_>,
        session: &str,
        turn: &str,
        event: i64,
        at_ms: i64,
    ) -> Result<()> {
        self.ensure_followup_in(tx, session, Some((event, at_ms)))?;
        let stopped: Option<(String, String, i64)> = tx
            .query_row(
                "SELECT o.id,o.client_id,o.revision FROM turns t JOIN external_operations o ON o.owner_id = ?1
                     AND o.id=json_extract(t.input_origin,'$.operation_id') AND o.session_id=t.session_id
                     AND o.client_id=json_extract(t.input_origin,'$.client_id')
                 WHERE t.owner_id = ?1 AND t.session_id=?2 AND t.turn_id=?3",
                params![self.owner_id(), session, turn],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((stopped, client_id, revision)) = stopped else {
            return Ok(());
        };
        let id = uuid::Uuid::now_v7().to_string();
        let args = json!({"request_key":key(turn),"session_id":session,"text":CONTINUE_TEXT,"delivery":"queue"});
        let args = serde_json::to_string(&args)?;
        let admitted = current_client(tx, self.owner_id(), &client_id, revision)
            .and_then(|client| session_scope(tx, self.owner_id(), &client, session, true))
            .and_then(|()| ensure_operation_room_in(tx, self.owner_id(), &client_id, args.len()));
        if let Err(error) = admitted {
            match error.to_string().as_str() {
                "external_unauthenticated" | "external_control_forbidden" | "not_found" => {}
                "operation_limit" => {
                    tracing::warn!(
                        session_id = session,
                        "no room to continue after the limit: operation_limit"
                    );
                }
                _ => return Err(error),
            }
            return Ok(());
        }
        let added = tx.execute(
            "INSERT INTO external_operations(owner_id,id,client_id,revision,request_key_hash,digest,tool,session_id,state,args,created_at,target_hat_id,result)
             SELECT ?1,?2,?3,?4,?5,?6,'session_prompt',s.id,'queued',?8,?9,s.hat_id,json_object('continues',json_object(
                 'operation_id',?10,'turn_id',?11,'at_ms',?12,
                 'scheduled_at',strftime('%Y-%m-%dT%H:%M:%SZ',?12/1000.0,'unixepoch')))
             FROM sessions s WHERE s.owner_id = ?1 AND s.id=?7
             ON CONFLICT(owner_id,client_id,request_key_hash) DO NOTHING",
            params![
                self.owner_id(),
                id,
                client_id,
                revision,
                key(turn),
                CONTINUATION,
                session,
                args,
                unix_now(),
                stopped,
                turn,
                at_ms
            ],
        )?;
        if added == 1 {
            announce_in(tx, self.owner_id(), &id)?;
        }
        Ok(())
    }

    /// Whether a continuation may still be sent: checked while it waits, when
    /// its turn opens and at the handoff to the host, with the client's grant.
    /// Any other operation passes.
    pub(crate) fn ensure_continuation_in(&self, conn: &Connection, command: &Command) -> Result<()> {
        if !self.is_external_continuation_in(conn, command)? {
            return Ok(());
        }
        let row: Option<(bool, bool, bool, bool, bool)> = conn
            .query_row(
                "SELECT (s.lifecycle IN ('active','parked','starting','failed')) AND s.close_requested=0,
                     s.lifecycle<>'failed', s.hat_id IS o.target_hat_id,
                     EXISTS(SELECT 1 FROM hosts h WHERE h.owner_id = ?1 AND h.id=s.host_id AND h.revoked_at IS NULL),
                     EXISTS(SELECT 1 FROM hat_auto_continue a WHERE a.owner_id = ?1 AND a.hat_id=s.hat_id)
                 FROM external_operations o JOIN sessions s ON s.owner_id = ?1 AND s.id=o.session_id
                 WHERE o.owner_id = ?1 AND o.id=?2",
                params![self.owner_id(), command.operation_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        let (open, resumable, same_hat, host, enabled) = row.unwrap_or_default();
        ensure!(open, "session_closed");
        ensure!(same_hat, "hat_changed");
        ensure!(host, "host_revoked");
        ensure!(enabled, "auto_continue_off");
        // It resumes a parked session only. A failed one holds no place among
        // the client's sessions, and the host may still have its last start.
        ensure!(resumable, "resume_failed");
        // Anything the operator or a client said since the limit, in a turn or
        // still waiting for one, is what the session goes on with.
        let superseded: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM external_operations o JOIN turns l ON l.owner_id = ?1
                     AND l.turn_id=json_extract(o.result,'$.continues.turn_id')
                 JOIN turns t ON t.owner_id = ?1 AND t.session_id=o.session_id AND t.rowid>l.rowid
                 WHERE o.owner_id = ?1 AND o.id=?2
                 AND json_extract(t.input_origin,'$.kind') IN ('operator','external_client')
                 AND COALESCE(json_extract(t.input_origin,'$.operation_id'),'')<>o.id)
             OR EXISTS(SELECT 1 FROM external_operations o JOIN external_operations n ON n.owner_id = ?1
                     AND n.session_id=o.session_id AND n.position>o.position AND n.tool='session_prompt'
                     AND n.digest<>o.digest AND n.state IN ('queued','running')
                 WHERE o.owner_id = ?1 AND o.id=?2)
             OR EXISTS(SELECT 1 FROM session_dispatch_queue q WHERE q.owner_id = ?1 AND q.target_id=?3
                 AND q.origin='operator' AND json_extract(q.input_origin,'$.kind')='operator'
                 AND q.state IN ('queued','waiting_config','awaiting_reconciliation','steering'))",
            params![self.owner_id(), command.operation_id, command.session_id],
            |r| r.get(0),
        )?;
        ensure!(!superseded, "superseded");
        Ok(())
    }

    /// Why a continuation will not be sent, or nothing while it may be.
    fn continuation_refusal_in(&self, conn: &Connection, command: &Command) -> Result<Option<String>> {
        // What ended the session or the hat says more than the lost access it causes.
        let refused = self
            .ensure_continuation_in(conn, command)
            .and_then(|()| self.external_grant_in(conn, command, None));
        let Err(error) = refused else { return Ok(None) };
        match error.to_string().as_str() {
            code @ ("session_closed" | "resume_failed" | "hat_changed" | "host_revoked" | "auto_continue_off"
            | "superseded") => Ok(Some(code.into())),
            "external_unauthenticated" | "external_control_forbidden" | "not_found" => Ok(Some("grant_changed".into())),
            _ => Err(error),
        }
    }

    /// Withdraw every waiting continuation that lost what it needs, so that the
    /// client and the operator read why before its time comes. Only reads while
    /// there is nothing to withdraw: one waits for hours, and the worker makes
    /// this pass every few seconds. What is due is checked when it is taken.
    pub(crate) fn settle_external_continuations(&self) -> Result<()> {
        let mut conn = self.conn();
        let waiting = {
            let mut stmt = conn.prepare(
                "SELECT id,client_id,revision,tool,session_id,turn_id FROM external_operations
                 WHERE owner_id = ?1 AND state='queued' AND digest=?2",
            )?;
            stmt.query_map(params![self.owner_id(), CONTINUATION], command_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut refused = Vec::new();
        for command in waiting {
            if let Some(code) = self.continuation_refusal_in(&conn, &command)? {
                refused.push((command, code));
            }
        }
        if refused.is_empty() {
            return Ok(());
        }
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        for (command, code) in &refused {
            let scope = Scope::Item {
                session: &command.session_id,
                id: &command.operation_id,
            };
            cancel_in(&tx, self.owner_id(), scope, code)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// `external_finish` of a continuation; `false` for any other operation.
    /// It keeps its link to the turn, waits again when the host never had it,
    /// and says why when it may no longer be sent.
    pub(crate) fn finish_continuation_in(
        &self,
        tx: &Transaction<'_>,
        command: &Command,
        state: &str,
        code: Option<&str>,
        result: Option<&Value>,
    ) -> Result<bool> {
        if !self.is_external_continuation_in(tx, command)? {
            return Ok(false);
        }
        let refusal = if state == "failed" {
            self.continuation_refusal_in(tx, command)?
        } else {
            None
        };
        let (state, code) = match &refusal {
            Some(refusal) if refusal != "resume_failed" => ("cancelled", Some(refusal.as_str())),
            Some(refusal) => (state, Some(refusal.as_str())),
            None if state == "failed" && code == Some("host_offline") => ("queued", None),
            None => (state, code),
        };
        tx.execute(
            "UPDATE external_operations SET state=?3,code=?4,
                 result=json_patch(COALESCE(?5,json_object()),json_patch(
                     CASE WHEN ?3<>'queued' AND json_extract(result,'$.delivery')='turn'
                         THEN json_object('delivery','turn','turn_id',turn_id) ELSE json_object() END,
                     json_object('continues',json(json_extract(result,'$.continues'))))),
                 turn_id=CASE WHEN ?3='queued' THEN NULL ELSE turn_id END,
                 request_id=CASE WHEN ?3='queued' THEN NULL ELSE request_id END,
                 args=CASE WHEN ?3='queued' THEN args ELSE json_object() END
             WHERE owner_id = ?1 AND id=?2 AND state IN ('queued','running','uncertain')",
            params![
                self.owner_id(),
                command.operation_id,
                state,
                code,
                result
                    .filter(|_| state != "queued")
                    .map(serde_json::to_string)
                    .transpose()?
            ],
        )?;
        announce_in(tx, self.owner_id(), &command.operation_id)?;
        Ok(true)
    }

    /// The operation whose turn a limit ended names the continuation and how
    /// far it is, so a client need not look for an operation it never sent.
    pub(crate) fn link_continuation_in(
        &self,
        conn: &Connection,
        identity: &ExternalIdentity,
        receipt: &mut Receipt,
    ) -> Result<()> {
        if let Some(result) = receipt.result.as_mut() {
            public(result);
        }
        let Some(turn) = receipt.turn_id.as_deref() else {
            return Ok(());
        };
        let next: Option<String> = conn
            .query_row(
                "SELECT id FROM external_operations WHERE owner_id = ?1 AND client_id=?2 AND request_key_hash=?3",
                params![self.owner_id(), identity.client.client_id, key(turn)],
                |r| r.get(0),
            )
            .optional()?;
        let Some(next) = next else { return Ok(()) };
        let next = self.external_own_receipt_in(conn, identity, &next)?;
        let scheduled = next
            .result
            .as_ref()
            .map(|result| result["continues"]["scheduled_at"].clone());
        receipt.result.get_or_insert_with(|| json!({}))["continuation"] = json!({
            "operation_id":next.operation_id,"state":next.state,"code":next.code,"scheduled_at":scheduled,
            "turn_id":next.turn_id,"outcome":next.outcome,
        });
        Ok(())
    }

    /// The client's continuations as the operator's queue lists them.
    pub(crate) fn queued_external_continuations_in(
        &self,
        conn: &Connection,
        session: &str,
    ) -> Result<Vec<QueuedPrompt>> {
        let mut stmt = conn.prepare(
            "SELECT o.id,c.label,CASE WHEN json_extract(o.result,'$.continues.at_ms')>unixepoch('subsec')*1000
                 THEN strftime('%Y-%m-%d %H:%M:%S UTC',json_extract(o.result,'$.continues.at_ms')/1000.0,'unixepoch') END
             FROM external_operations o JOIN external_clients c ON c.owner_id = ?1 AND c.id=o.client_id
             WHERE o.owner_id = ?1 AND o.session_id=?2 AND o.state='queued' AND o.digest=?3 ORDER BY o.position",
        )?;
        Ok(stmt
            .query_map(params![self.owner_id(), session, CONTINUATION], |r| {
                Ok(QueuedPrompt {
                    id: r.get(0)?,
                    content: vec![StoredBlock::Text {
                        text: CONTINUE_TEXT.into(),
                    }],
                    state: "queued".into(),
                    reason: r.get::<_, Option<String>>(2)?.map(|at| format!("Scheduled for {at}.")),
                    retryable: None,
                    external_client: Some(r.get(1)?),
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use crate::{AppState, external_clients::ExternalIdentity, external_control::Command, external_fixture::world};
    use hennery_kernel::secret::unix_now;
    use hennery_proto::frames::{SessionBody, TurnOutcome};
    use rusqlite::params;
    use serde_json::{Value, json};

    type Change = fn(&AppState, &ExternalIdentity);
    fn hat(state: &AppState) -> String {
        state.hosts.host("host").unwrap().unwrap().default_hat_id
    }
    fn switch(state: &AppState, on: bool) {
        state.store.hat_auto_continue(&hat(state), Some(on)).unwrap();
    }
    fn prompt(state: &AppState, identity: &ExternalIdentity, key: &str) -> String {
        let args = json!({"request_key":key,"session_id":"session","text":key});
        let receipt = state.store.external_admit(identity, "session_prompt", key, &args);
        receipt.unwrap().operation_id
    }
    /// Open the turn of the operation the worker would take next.
    fn open(state: &AppState, turn: &str) -> Command {
        let (mut command, args) = state.store.external_pending().unwrap().remove(0);
        assert!(state.store.external_begin(&command).unwrap());
        command.turn_id = Some(turn.into());
        let content = vec![json!({"type":"text","text":args["text"]})];
        let checked = crate::content::check(content).unwrap();
        state
            .store
            .open_prompt_authorized("session", turn, &checked, &mut None, None, Some(&command))
            .unwrap();
        command
    }
    fn ingest(state: &AppState, fact: &SessionBody) {
        let next: u64 = state
            .store
            .conn()
            .query_row("SELECT COALESCE(MAX(host_seq),0)+1 FROM events", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap() as u64;
        state.store.ingest("session", next, fact).unwrap();
    }
    fn end(state: &AppState, turn: &str, outcome: TurnOutcome, error: Option<String>) {
        ingest(
            state,
            &SessionBody::TurnStarted {
                turn_id: turn.into(),
                request_id: turn.into(),
            },
        );
        ingest(
            state,
            &SessionBody::TurnEnded {
                turn_id: turn.into(),
                outcome,
                error,
                usage: None,
                stop_reason: None,
            },
        );
    }
    fn limit(state: &AppState, turn: &str) -> i64 {
        let resets_at = unix_now() + 3600;
        let error = format!("Usage limit reached: {}", json!({"resets_at":resets_at}));
        end(state, turn, TurnOutcome::Failed, Some(error));
        resets_at
    }
    /// A client's turn that a limit ended, in a hat that continues by itself.
    fn limited() -> (tempfile::TempDir, AppState, ExternalIdentity, String) {
        let (dir, state, identity) = world();
        switch(&state, true);
        let first = prompt(&state, &identity, "work");
        open(&state, "turn");
        limit(&state, "turn");
        (dir, state, identity, first)
    }
    fn receipt(state: &AppState, identity: &ExternalIdentity, id: &str) -> Value {
        let receipt = state.store.external_operation(identity, Some(id), None).unwrap();
        serde_json::to_value(receipt).unwrap()
    }
    fn continuations(state: &AppState) -> Vec<(String, String, Option<String>)> {
        let conn = state.store.conn();
        let mut stmt = conn
            .prepare("SELECT id,state,code FROM external_operations WHERE digest='continuation' ORDER BY position")
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }
    fn verdicts(state: &AppState) -> Vec<(String, Option<String>)> {
        continuations(state)
            .into_iter()
            .map(|(_, state, code)| (state, code))
            .collect()
    }
    fn cancelled(code: &str) -> Vec<(String, Option<String>)> {
        vec![("cancelled".into(), Some(code.into()))]
    }
    /// Bring the reset of everything scheduled into the past.
    fn reset_passed(state: &AppState) {
        state
            .store
            .conn()
            .execute(
                "UPDATE external_operations SET result=json_set(result,'$.continues.at_ms',1) WHERE digest='continuation'",
                [],
            )
            .unwrap();
    }

    #[test]
    fn a_limit_schedules_the_client_s_own_continuation_for_the_reset() {
        let (_dir, state, identity) = world();
        switch(&state, true);
        prompt(&state, &identity, "work");
        open(&state, "turn");
        limit(&state, "turn");
        let scheduled = continuations(&state);
        assert_eq!(scheduled.len(), 1);
        let (client, revision, args): (String, i64, String) = state
            .store
            .conn()
            .query_row(
                "SELECT client_id,revision,args FROM external_operations WHERE id=?1",
                [&scheduled[0].0],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            (client, revision),
            (identity.client.client_id.clone(), identity.client.revision)
        );
        let args: Value = serde_json::from_str(&args).unwrap();
        assert_eq!(args["text"], "Continue the interrupted task from where you left off.");
        assert!(
            state.store.external_pending().unwrap().is_empty(),
            "it waits for the reset"
        );
        reset_passed(&state);
        open(&state, "next");
        let origin: String = state
            .store
            .conn()
            .query_row("SELECT input_origin FROM turns WHERE turn_id='next'", [], |r| r.get(0))
            .unwrap();
        let origin: Value = serde_json::from_str(&origin).unwrap();
        assert_eq!(origin["kind"], "external_client", "never the operator");
        assert_eq!(origin["operation_id"], scheduled[0].0);
    }

    #[test]
    fn nothing_is_scheduled_without_the_switch_a_limit_or_a_reset() {
        let failed = |error: &str| (TurnOutcome::Failed, Some(error.to_owned()));
        let limit = format!("Usage limit reached: {}", json!({"resets_at":unix_now() + 3600}));
        for (on, (outcome, error)) in [
            (false, failed(&limit)),
            (true, failed("the adapter crashed")),
            (true, failed("Usage limit reached")),
            (
                true,
                failed(&format!("Usage limit reached: {}", json!({"resets_at":1}))),
            ),
            (true, (TurnOutcome::Cancelled, Some(limit.clone()))),
        ] {
            let (_dir, state, identity) = world();
            switch(&state, on);
            prompt(&state, &identity, "work");
            open(&state, "turn");
            end(&state, "turn", outcome, error.clone());
            assert!(continuations(&state).is_empty(), "{on} {outcome:?} {error:?}");
        }
    }

    #[test]
    fn a_session_parked_by_hand_or_with_a_client_s_waiting_prompt_gets_none() {
        let blocks: [Change; 2] = [
            |state, _| {
                state
                    .store
                    .conn()
                    .execute("UPDATE sessions SET prompt_queue_held=1", [])
                    .unwrap();
            },
            |state, identity| {
                prompt(state, identity, "second");
            },
        ];
        for block in blocks {
            let (_dir, state, identity) = world();
            switch(&state, true);
            prompt(&state, &identity, "work");
            open(&state, "turn");
            block(&state, &identity);
            limit(&state, "turn");
            assert!(continuations(&state).is_empty());
        }
    }

    /// As with the operator's own turn: the failure fails what they had queued,
    /// which they may retry, and that replaces the continuation.
    #[test]
    fn a_message_the_operator_had_queued_fails_with_the_turn_and_its_retry_wins() {
        use hennery_proto::frames::{AgentIsolation, Capabilities};
        let (_dir, state, identity) = world();
        let (mailbox, _frames) = tokio::sync::mpsc::unbounded_channel();
        let socket = state
            .hub
            .register("host", mailbox, Capabilities(vec![]), AgentIsolation::default())
            .unwrap();
        state.hub.mark_ready("host", socket.conn_id);
        switch(&state, true);
        prompt(&state, &identity, "work");
        open(&state, "turn");
        let text = crate::content::check(vec![json!({"type":"text","text":"mine"})]).unwrap();
        let mine = state.store.enqueue_operator_prompt("session", &text).unwrap();
        limit(&state, "turn");
        let queue = state.store.operator_prompt_queue("session").unwrap();
        let states: Vec<_> = queue.iter().map(|item| item.state.as_str()).collect();
        assert_eq!(states, ["failed", "queued"]);
        state.store.retry_operator_prompt("session", &mine, &state.hub).unwrap();
        assert_eq!(verdicts(&state), cancelled("superseded"));
    }

    #[test]
    fn a_client_that_lost_its_grant_during_the_turn_gets_none() {
        let (_dir, state, identity) = world();
        switch(&state, true);
        prompt(&state, &identity, "work");
        open(&state, "turn");
        state.store.revoke_external_client(&identity.client.client_id).unwrap();
        limit(&state, "turn");
        assert!(continuations(&state).is_empty());
    }

    #[test]
    fn a_client_at_its_limit_of_receipts_gets_none_and_the_failure_is_kept() {
        let (_dir, state, identity) = world();
        switch(&state, true);
        prompt(&state, &identity, "work");
        open(&state, "turn");
        {
            let conn = state.store.conn();
            for n in 0..crate::external_control_store::PENDING_OPERATION_LIMIT {
                conn.execute(
                    "INSERT INTO external_operations(owner_id,id,client_id,revision,request_key_hash,digest,tool,session_id,state,args,created_at)
                     VALUES(?1,?2,?3,1,?2,'x','session_update','elsewhere','queued','{}',0)",
                    params![state.store.owner_id(), format!("busy-{n}"), identity.client.client_id],
                )
                .unwrap();
            }
        }
        limit(&state, "turn");
        assert!(continuations(&state).is_empty());
        let outcome: String = state
            .store
            .conn()
            .query_row("SELECT outcome FROM turns WHERE turn_id='turn'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(outcome, "failed");
    }

    #[test]
    fn one_stop_has_one_continuation_and_a_new_stop_has_its_own() {
        let (_dir, state, _identity, _) = limited();
        let event = state.store.events("session", 0, 100).unwrap();
        let event = event.iter().rfind(|e| e.kind == "turn_ended").unwrap().event_id;
        let error = format!("Usage limit reached: {}", json!({"resets_at":unix_now() + 3600}));
        {
            let mut conn = state.store.conn();
            let tx = conn.transaction().unwrap();
            let ts = crate::store::now();
            state
                .store
                .auto_continue_in(&tx, "session", "turn", event, &error, &ts)
                .unwrap();
            tx.commit().unwrap();
        }
        assert_eq!(continuations(&state).len(), 1, "the same stop again");
        reset_passed(&state);
        open(&state, "again");
        limit(&state, "again");
        assert_eq!(continuations(&state).len(), 2, "the continuation met the limit too");
    }

    #[test]
    fn the_client_reads_the_schedule_and_its_result_from_the_operation_it_knows() {
        let (_dir, state, identity, first) = limited();
        let read = receipt(&state, &identity, &first);
        assert_eq!(
            (&read["state"], &read["outcome"]),
            (&json!("completed"), &json!("failed"))
        );
        let id = continuations(&state)[0].0.clone();
        let link = &read["result"]["continuation"];
        assert_eq!((&link["operation_id"], &link["state"]), (&json!(id), &json!("queued")));
        assert!(link["scheduled_at"].as_str().unwrap().ends_with('Z'), "{link}");
        let own = receipt(&state, &identity, &id);
        assert_eq!(own["result"]["continues"]["operation_id"], first);
        assert_eq!(own["result"]["continues"]["turn_id"], "turn");
        reset_passed(&state);
        let command = open(&state, "next");
        let sent = json!({"turn_id":"next"});
        state
            .store
            .external_finish(&command, "running", None, Some(&sent))
            .unwrap();
        end(&state, "next", TurnOutcome::Completed, None);
        state.store.external_settle_operations().unwrap();
        let own = receipt(&state, &identity, &id);
        assert_eq!(
            (&own["state"], &own["outcome"]),
            (&json!("completed"), &json!("completed"))
        );
        assert_eq!(own["result"]["delivery"], "turn");
        assert_eq!(
            own["result"]["continues"]["operation_id"], first,
            "kept through delivery"
        );
        let link = receipt(&state, &identity, &first)["result"]["continuation"].clone();
        assert_eq!(
            (&link["state"], &link["outcome"]),
            (&json!("completed"), &json!("completed"))
        );
        assert_eq!(link["turn_id"], "next");
    }

    #[tokio::test]
    async fn the_client_s_queue_lists_it_with_its_time_and_can_withdraw_but_not_edit_it() {
        let (_dir, state, identity, first) = limited();
        let id = continuations(&state)[0].0.clone();
        let queue = crate::external_tools::invoke(&state, &identity, "session_queue", json!({"session_id":"session"}));
        let queue = queue.await.unwrap();
        let rows = queue["data"]["operations"].as_array().unwrap();
        let row = rows.iter().find(|row| row["operation_id"] == id).unwrap();
        assert_eq!((&row["state"], &row["withdrawable"]), (&json!("queued"), &json!(true)));
        assert_eq!(row["continues"]["operation_id"], first);
        assert!(row["continues"]["scheduled_at"].is_string());
        let change = |tool: &'static str, args: Value| {
            let (state, identity) = (state.clone(), identity.clone());
            async move {
                let key = args["request_key"].as_str().unwrap().to_owned();
                state.store.external_admit(&identity, tool, &key, &args).unwrap();
                let (command, args) = state.store.external_pending().unwrap().remove(0);
                state.store.external_begin(&command).unwrap();
                let done = crate::external_tools::execute(&state, &command, args).await;
                state.store.external_finish(&command, "failed", None, None).unwrap();
                done
            }
        };
        let args = json!({"request_key":"edit","session_id":"session","operation_id":id,"text":"other"});
        let refused = change("session_queue_update", args).await.unwrap_err();
        assert_eq!(refused.to_string(), "not_editable");
        let args = json!({"request_key":"stop","session_id":"session","operation_id":id});
        change("operation_cancel", args).await.unwrap();
        assert_eq!(verdicts(&state), cancelled("client_cancelled"));
        let link = receipt(&state, &identity, &first)["result"]["continuation"].clone();
        assert_eq!(
            (&link["state"], &link["code"]),
            (&json!("cancelled"), &json!("client_cancelled"))
        );
    }

    #[test]
    fn a_newer_message_from_the_operator_or_any_client_takes_its_place_at_once() {
        let (_dir, state, identity, _) = limited();
        let newer = prompt(&state, &identity, "newer");
        assert_eq!(verdicts(&state), cancelled("superseded"));
        assert_eq!(state.store.external_pending().unwrap()[0].0.operation_id, newer);

        let (_dir, state, ..) = limited();
        let text = crate::content::check(vec![json!({"type":"text","text":"mine"})]).unwrap();
        state.store.enqueue_operator_prompt("session", &text).unwrap();
        assert_eq!(verdicts(&state), cancelled("superseded"));

        let (_dir, state, ..) = limited();
        let content = [json!({"type":"text","text":"mine"})];
        assert!(state.store.open_turn("session", "direct", &content).unwrap());
        assert_eq!(verdicts(&state), cancelled("superseded"));
    }

    #[test]
    fn a_message_that_came_while_it_was_being_sent_still_takes_its_place() {
        // The operator's turn opens between the worker's claim and its turn.
        let (_dir, state, ..) = limited();
        reset_passed(&state);
        let (command, _) = state.store.external_pending().unwrap().remove(0);
        assert!(state.store.external_begin(&command).unwrap());
        let content = [json!({"type":"text","text":"mine"})];
        assert!(state.store.open_turn("session", "direct", &content).unwrap());
        state.store.external_finish(&command, "queued", None, None).unwrap();
        state.store.external_settle_operations().unwrap();
        state.store.settle_external_continuations().unwrap();
        assert_eq!(verdicts(&state), cancelled("superseded"));

        // Another client's prompt is admitted in the same gap.
        let (_dir, state, identity, _) = limited();
        reset_passed(&state);
        let (command, _) = state.store.external_pending().unwrap().remove(0);
        assert!(state.store.external_begin(&command).unwrap());
        let newer = prompt(&state, &identity, "newer");
        state.store.external_finish(&command, "queued", None, None).unwrap();
        state.store.external_settle_operations().unwrap();
        state.store.settle_external_continuations().unwrap();
        assert_eq!(verdicts(&state), cancelled("superseded"));
        assert_eq!(state.store.external_pending().unwrap()[0].0.operation_id, newer);
    }

    #[test]
    fn it_survives_a_return_to_the_queue_and_a_restart_and_runs_once() {
        let (dir, state, ..) = limited();
        reset_passed(&state);
        let (command, _) = state.store.external_pending().unwrap().remove(0);
        assert!(state.store.external_begin(&command).unwrap());
        state.store.external_finish(&command, "queued", None, None).unwrap();
        let store = crate::store::Store::open(&dir.path().join("db")).unwrap();
        store.external_recover_operations().unwrap();
        store.external_settle_operations().unwrap();
        let pending = store.external_pending().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].0.operation_id, command.operation_id);
        assert!(store.external_begin(&command).unwrap());
        assert!(!store.external_begin(&command).unwrap(), "claimed once");
        assert!(store.external_pending().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_host_that_is_away_at_the_reset_is_waited_for() {
        let (_dir, state, identity, first) = limited();
        reset_passed(&state);
        let waiting = vec![("queued".to_owned(), None)];
        let (mut command, args) = state.store.external_pending().unwrap().remove(0);
        crate::external_control::execute(&state, &mut command, args)
            .await
            .unwrap();
        assert_eq!(verdicts(&state), waiting, "no host is connected");

        // It left after the turn opened and before the prompt was handed over.
        let command = open(&state, "unsent");
        state.store.abandon_turn("session", "unsent").unwrap();
        let answer = json!({"code":"host_offline","message":"the host is not connected"});
        let finish = |state: &AppState, code| {
            state
                .store
                .external_finish(&command, "failed", Some(code), Some(&answer))
                .unwrap()
        };
        finish(&state, "host_offline");
        assert_eq!(verdicts(&state), waiting);
        let link = receipt(&state, &identity, &first)["result"]["continuation"].clone();
        assert_eq!((&link["state"], &link["turn_id"]), (&json!("queued"), &Value::Null));

        // Any other answer is final, and the client reads it.
        let command = open(&state, "sent");
        state.store.abandon_turn("session", "sent").unwrap();
        state
            .store
            .external_finish(&command, "failed", Some("start_failed"), None)
            .unwrap();
        assert_eq!(verdicts(&state), vec![("failed".into(), Some("start_failed".into()))]);
    }

    #[test]
    fn a_park_by_hand_holds_it_until_the_session_is_resumed() {
        let (_dir, state, ..) = limited();
        reset_passed(&state);
        let held = |value: i64| {
            let conn = state.store.conn();
            conn.execute("UPDATE sessions SET lifecycle='parked',prompt_queue_held=?1", [value])
                .unwrap();
        };
        held(1);
        state.store.external_settle_operations().unwrap();
        state.store.settle_external_continuations().unwrap();
        assert!(state.store.external_pending().unwrap().is_empty());
        held(0);
        assert_eq!(
            state.store.external_pending().unwrap().len(),
            1,
            "an idle park does not hold it"
        );
    }

    #[test]
    fn switching_the_hat_off_cancels_it_and_leaves_the_operator_s_messages() {
        let (_dir, state, identity, first) = limited();
        switch(&state, false);
        assert_eq!(verdicts(&state), cancelled("auto_continue_off"));
        let link = receipt(&state, &identity, &first)["result"]["continuation"].clone();
        assert_eq!(link["code"], "auto_continue_off");
        switch(&state, true);
        assert_eq!(
            verdicts(&state),
            cancelled("auto_continue_off"),
            "it does not come back"
        );
        assert!(state.store.external_pending().unwrap().is_empty());
    }

    #[test]
    fn authority_lost_before_the_reset_cancels_it_with_a_reason() {
        let sql = |state: &AppState, sql: &str| {
            state.store.conn().execute(sql, []).unwrap();
        };
        let cases: [(&str, &str); 6] = [
            ("UPDATE external_clients SET control_sessions=0", "grant_changed"),
            ("UPDATE external_clients SET expires_at=1", "grant_changed"),
            ("DELETE FROM external_client_hats", "grant_changed"),
            ("UPDATE hosts SET revoked_at=1", "host_revoked"),
            ("UPDATE sessions SET hat_id='elsewhere'", "hat_changed"),
            ("UPDATE sessions SET lifecycle='closed'", "session_closed"),
        ];
        for (change, code) in cases {
            let (_dir, state, ..) = limited();
            sql(&state, change);
            state.store.external_settle_operations().unwrap();
            state.store.settle_external_continuations().unwrap();
            assert_eq!(verdicts(&state), cancelled(code), "{change}");
        }
        let (_dir, state, identity, _) = limited();
        state.store.revoke_external_client(&identity.client.client_id).unwrap();
        assert_eq!(verdicts(&state), cancelled("grant_changed"));
    }

    #[test]
    fn authority_lost_between_the_claim_and_the_turn_opens_none() {
        let (_dir, state, ..) = limited();
        reset_passed(&state);
        let (mut command, _) = state.store.external_pending().unwrap().remove(0);
        assert!(state.store.external_begin(&command).unwrap());
        switch(&state, false);
        command.turn_id = Some("late".into());
        let checked = crate::content::check(vec![json!({"type":"text","text":"go"})]).unwrap();
        let refused = state
            .store
            .open_prompt_authorized("session", "late", &checked, &mut None, None, Some(&command));
        assert_eq!(refused.err().unwrap().to_string(), "auto_continue_off");
        state
            .store
            .external_finish(&command, "failed", Some("internal"), None)
            .unwrap();
        assert_eq!(verdicts(&state), cancelled("auto_continue_off"));
    }

    #[test]
    fn an_idle_schedule_takes_no_write_lock() {
        let (dir, state, ..) = limited();
        // Settle what the limited turn left first.
        state.store.external_settle_operations().unwrap();
        state.store.settle_external_continuations().unwrap();
        let writer = rusqlite::Connection::open(dir.path().join("db")).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        let started = std::time::Instant::now();
        state.store.external_settle_operations().unwrap();
        state.store.settle_external_continuations().unwrap();
        assert!(started.elapsed() < std::time::Duration::from_millis(500));
    }

    #[test]
    fn the_operator_sees_it_in_the_queue_and_can_only_remove_it() {
        let (_dir, state, identity, _) = limited();
        let queue = state.store.operator_prompt_queue("session").unwrap();
        assert_eq!(queue.len(), 1);
        let item = serde_json::to_value(&queue[0]).unwrap();
        assert_eq!(item["external_client"], "test", "the client's label");
        assert_eq!(item["state"], "queued");
        assert!(item["reason"].as_str().unwrap().starts_with("Scheduled for"));
        let id = queue[0].id.clone();
        let edit = state.store.edit_operator_prompt("session", &id, "other");
        assert_eq!(edit.unwrap_err().to_string(), "queue_item_unavailable");
        assert!(state.store.remove_operator_prompt("session", &id).unwrap());
        assert_eq!(verdicts(&state), cancelled("operator_cancelled"));
        assert!(state.store.operator_prompt_queue("session").unwrap().is_empty());
        assert!(!state.store.remove_operator_prompt("session", &id).unwrap());
        // An ordinary prompt of a client is neither listed nor removable.
        let own = prompt(&state, &identity, "ordinary");
        assert!(state.store.operator_prompt_queue("session").unwrap().is_empty());
        assert!(!state.store.remove_operator_prompt("session", &own).unwrap());
    }

    #[test]
    fn every_change_of_it_is_announced_to_open_windows() {
        let dirty = |state: &AppState| -> bool {
            let conn = state.store.conn();
            let dirty = conn
                .query_row("SELECT prompt_queue_dirty FROM sessions", [], |r| r.get(0))
                .unwrap();
            conn.execute("UPDATE sessions SET prompt_queue_dirty=0", []).unwrap();
            dirty
        };
        let changes: [(&str, Change); 5] = [
            ("switch", |state, _| switch(state, false)),
            ("revoked", |state, identity| {
                state.store.revoke_external_client(&identity.client.client_id).unwrap();
            }),
            ("expired", |state, _| {
                let sql = "UPDATE external_clients SET expires_at=1";
                state.store.conn().execute(sql, []).unwrap();
                state.store.external_settle_operations().unwrap();
                state.store.settle_external_continuations().unwrap();
            }),
            ("superseded", |state, identity| {
                prompt(state, identity, "newer");
            }),
            ("sent", |state, _| {
                reset_passed(state);
                open(state, "next");
            }),
        ];
        for (name, change) in changes {
            let (_dir, state, identity, _) = limited();
            assert!(dirty(&state), "scheduled");
            assert!(!dirty(&state));
            change(&state, &identity);
            assert!(dirty(&state), "{name}");
        }
    }

    #[test]
    fn a_message_from_another_session_neither_waits_for_it_nor_removes_it() {
        let (_dir, state, ..) = limited();
        let text = crate::content::check(vec![json!({"type":"text","text":"from a peer"})]).unwrap();
        let id = state.store.enqueue_operator_prompt("session", &text);
        // The peer path shares the queue; only its origin differs.
        let id = id.unwrap();
        state
            .store
            .conn()
            .execute(
                "UPDATE external_operations SET state='queued',code=NULL WHERE digest='continuation'",
                [],
            )
            .unwrap();
        state
            .store
            .conn()
            .execute(
                "UPDATE session_dispatch_queue SET input_origin=json_object('kind','peer','session_id','p','operation_id',?1) WHERE operation_id=?1",
                [&id],
            )
            .unwrap();
        assert!(state.store.operator_dispatch_ready("session").unwrap());
        state.store.external_settle_operations().unwrap();
        state.store.settle_external_continuations().unwrap();
        assert_eq!(verdicts(&state), vec![("queued".into(), None)]);
    }

    #[test]
    fn a_deleted_session_leaves_no_turn_id_in_the_receipt() {
        let (_dir, state, identity, _) = limited();
        let id = continuations(&state)[0].0.clone();
        state.store.close_now("session").unwrap();
        state.store.delete_session("session", None).unwrap();
        let read = receipt(&state, &identity, &id);
        assert_eq!(read["code"], "gone");
        let key = read["request_key_hash"].as_str().unwrap();
        let hash = key.strip_prefix("continuation:").unwrap();
        assert!(hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()), "{key}");
    }

    fn sql(state: &AppState, sql: &str) {
        state.store.conn().execute(sql, []).unwrap();
    }

    fn waiting() -> Vec<(String, Option<String>)> {
        vec![("queued".into(), None)]
    }

    #[test]
    fn a_refused_message_from_another_session_leaves_it_waiting() {
        for reconciled in [false, true] {
            let (_dir, state, ..) = limited();
            let text = crate::content::check(vec![json!({"type":"text","text":"peer"})]).unwrap();
            let id = state.store.enqueue_operator_prompt("session", &text).unwrap();
            for change in [
                "UPDATE external_operations SET state='queued',code=NULL WHERE digest='continuation'".to_owned(),
                format!(
                    "UPDATE session_dispatch_queue SET state='awaiting_reconciliation',
                     input_origin=json_object('kind','peer','session_id','p','operation_id','{id}') WHERE operation_id='{id}'"
                ),
                format!(
                    "UPDATE session_operations SET state='awaiting_reconciliation',turn_id='peer',request_id='request' WHERE operation_id='{id}'"
                ),
                format!(
                    "INSERT INTO turns(owner_id,session_id,turn_id,content,created_at,operator_queued,input_origin)
                     SELECT owner_id,target_id,'peer',payload,'2026-12-29',1,input_origin FROM session_dispatch_queue WHERE operation_id='{id}'"
                ),
                "UPDATE sessions SET open_turn_id='peer'".to_owned(),
            ] {
                sql(&state, &change);
            }
            if reconciled {
                use hennery_proto::frames::{Capabilities, Capability};
                let host = serde_json::to_string(&Capabilities(vec![Capability::PromptMailboxSnapshot])).unwrap();
                sql(&state, &format!("UPDATE hosts SET capabilities='{host}'"));
                let attached = [serde_json::from_value(json!({"session_id":"session","last_seq":2})).unwrap()];
                state.store.reconcile_host("host", &attached).unwrap();
            } else {
                let store = &state.store;
                assert!(
                    store
                        .reject_operator_prompt("host", "request", "turn_in_progress")
                        .unwrap()
                );
            }
            let peer: String = state
                .store
                .conn()
                .query_row("SELECT state FROM session_dispatch_queue", [], |r| r.get(0))
                .unwrap();
            assert_eq!(peer, "queued", "reconciled: {reconciled}");
            assert_eq!(verdicts(&state), waiting(), "reconciled: {reconciled}");
        }
    }

    fn resume(state: &AppState, command: &Command) -> crate::store::ResumeRequest {
        let context = crate::store::McpContext::NONE;
        let store = &state.store;
        store
            .request_resume_authorized("session", &hat(state), context, Some(command))
            .unwrap()
    }

    fn reopened(dir: &tempfile::TempDir) -> crate::store::Store {
        let store = crate::store::Store::open(&dir.path().join("db")).unwrap();
        store.external_recover_operations().unwrap();
        store.external_settle_operations().unwrap();
        store
    }

    /// The collector stops after the resume was confirmed and before the
    /// prompt's turn, or before the turn's handoff. Neither sent the prompt.
    #[test]
    fn a_restart_before_the_handoff_returns_a_prompt_to_the_queue_with_its_text() {
        for (ordinary, opened) in [(false, false), (true, false), (false, true), (true, true)] {
            let (dir, state, identity) = if ordinary {
                let (dir, state, identity) = world();
                prompt(&state, &identity, "work");
                (dir, state, identity)
            } else {
                let (dir, state, identity, _) = limited();
                reset_passed(&state);
                (dir, state, identity)
            };
            sql(&state, "UPDATE sessions SET lifecycle='parked'");
            let (mut command, args) = state.store.external_pending().unwrap().remove(0);
            let crate::store::ResumeRequest::Starting { mcp, .. } = resume(&state, &command) else {
                panic!("not starting")
            };
            let request = mcp.request_id();
            {
                let conn = state.store.conn();
                state.store.external_handoff_in(&conn, &command, "resume").unwrap();
                state.store.external_request_in(&conn, &command, &request).unwrap();
            }
            ingest(&state, &SessionBody::session_started(request, "agent"));
            assert!(state.store.external_begin(&command).unwrap());
            if opened {
                command.turn_id = Some("unsent".into());
                let content = vec![json!({"type":"text","text":args["text"]})];
                let content = crate::content::check(content).unwrap();
                let store = &state.store;
                store
                    .open_prompt_authorized("session", "unsent", &content, &mut None, None, Some(&command))
                    .unwrap();
            }
            let store = reopened(&dir);
            let read = receipt(&state, &identity, &command.operation_id);
            assert_eq!((&read["state"], &read["turn_id"]), (&json!("queued"), &Value::Null));
            assert_eq!(read["result"].get("delivery"), None, "{read}");
            let pending = store.external_pending().unwrap();
            assert_eq!(pending.len(), 1, "ordinary {ordinary}, opened {opened}");
            assert_eq!(pending[0].1, args);
        }
    }

    /// An older collector left it `uncertain` and without its text.
    #[test]
    fn a_prompt_stuck_after_its_resume_no_longer_holds_the_session() {
        let (dir, state, identity) = world();
        let stuck = prompt(&state, &identity, "stuck");
        sql(
            &state,
            "UPDATE external_operations SET state='uncertain',code='delivery_unknown',args='{}',request_id='resume'",
        );
        let newer = prompt(&state, &identity, "newer");
        let store = reopened(&dir);
        let read = receipt(&state, &identity, &stuck);
        assert_eq!(
            (&read["state"], &read["code"]),
            (&json!("failed"), &json!("not_delivered"))
        );
        assert_eq!(store.external_pending().unwrap()[0].0.operation_id, newer);
    }

    #[test]
    fn switching_off_ends_one_already_claimed_even_when_switched_on_again() {
        for opened in [false, true] {
            let (_dir, state, identity, first) = limited();
            reset_passed(&state);
            let command = if opened {
                open(&state, "unsent")
            } else {
                let (command, _) = state.store.external_pending().unwrap().remove(0);
                assert!(state.store.external_begin(&command).unwrap());
                command
            };
            switch(&state, false);
            switch(&state, true);
            let store = &state.store;
            let step = if opened { "prompt" } else { "start" };
            assert!(store.external_handoff_in(&store.conn(), &command, step).is_err());
            assert!(store.external_guard_in(&store.conn(), &command, None).is_err());
            store.external_unsent(&command, "prompt").unwrap();
            store
                .external_finish(&command, "failed", Some("internal"), None)
                .unwrap();
            assert_eq!(verdicts(&state), cancelled("auto_continue_off"), "opened: {opened}");
            let link = receipt(&state, &identity, &first)["result"]["continuation"].clone();
            assert_eq!(link["turn_id"], Value::Null, "{link}");
        }
        // One the host has is work in progress: it runs on.
        let (_dir, state, ..) = limited();
        reset_passed(&state);
        let command = open(&state, "sent");
        let store = &state.store;
        store.external_request_in(&store.conn(), &command, "request").unwrap();
        switch(&state, false);
        assert_eq!(verdicts(&state), vec![("running".into(), None)]);
    }

    /// The collector stops before the worker sees that its handoff was refused.
    #[test]
    fn switching_off_leaves_no_open_turn_behind_when_the_collector_stops() {
        let (dir, state, identity, _) = limited();
        reset_passed(&state);
        open(&state, "unsent");
        switch(&state, false);
        reopened(&dir);
        let session = state.store.find_session("session").unwrap().unwrap();
        assert_eq!(session.open_turn_id, None);
        let turns = "SELECT count(*) FROM turns WHERE turn_id='unsent'";
        let turns: i64 = state.store.conn().query_row(turns, [], |r| r.get(0)).unwrap();
        assert_eq!(turns, 0);
        // The session takes the next prompt.
        let next = prompt(&state, &identity, "next");
        assert_eq!(state.store.external_pending().unwrap()[0].0.operation_id, next);
        // A turn the host has stays open.
        let (_dir, state, ..) = limited();
        reset_passed(&state);
        let command = open(&state, "sent");
        let store = &state.store;
        store.external_request_in(&store.conn(), &command, "request").unwrap();
        switch(&state, false);
        let session = store.find_session("session").unwrap().unwrap();
        assert_eq!(session.open_turn_id.as_deref(), Some("sent"));
    }

    #[test]
    fn a_park_by_hand_while_the_worker_has_it_is_not_undone() {
        let (_dir, state, ..) = limited();
        reset_passed(&state);
        let (command, _) = state.store.external_pending().unwrap().remove(0);
        sql(&state, "UPDATE sessions SET lifecycle='parked',prompt_queue_held=1");
        assert!(matches!(resume(&state, &command), crate::store::ResumeRequest::Busy(_)));
        assert_eq!(lifecycle(&state), "parked");
        assert!(state.store.external_pending().unwrap().is_empty(), "still held");
        assert_eq!(verdicts(&state), waiting());
        // The client's own new prompt resumes a parked session, as before.
        let (_dir, state, identity) = world();
        prompt(&state, &identity, "work");
        let (command, _) = state.store.external_pending().unwrap().remove(0);
        sql(&state, "UPDATE sessions SET lifecycle='parked',prompt_queue_held=1");
        assert!(matches!(
            resume(&state, &command),
            crate::store::ResumeRequest::Starting { .. }
        ));
    }

    fn lifecycle(state: &AppState) -> String {
        state.store.find_session("session").unwrap().unwrap().lifecycle
    }

    /// What the worker does with an operation it takes from the queue.
    async fn work(state: &AppState) {
        let (mut command, args) = state.store.external_pending().unwrap().remove(0);
        if let Err(error) = crate::external_control::execute(state, &mut command, args).await {
            let code = error.to_string();
            state
                .store
                .external_finish(&command, "failed", Some(&code), None)
                .unwrap();
        }
    }

    /// What the connected host does with the resume it is asked for.
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Host {
        LeavesBefore,
        LeavesAfter,
        Refuses,
    }

    fn connect(state: &AppState, host: Host) {
        use hennery_proto::frames::{AgentIsolation, Capabilities, Capability, CollectorFrame, HostFrame};
        let (mailbox, mut frames) = tokio::sync::mpsc::unbounded_channel();
        let capabilities = Capabilities(vec![Capability::ResolvePath]);
        let socket = state
            .hub
            .register("host", mailbox, capabilities, AgentIsolation::default())
            .unwrap();
        state.hub.mark_ready("host", socket.conn_id);
        let state = state.clone();
        tokio::spawn(async move {
            let mut resolved = 0;
            while let Some(frame) = frames.recv().await {
                match frame {
                    CollectorFrame::ResolvePath { request_id, path } => {
                        resolved += 1;
                        // The preflight asks once and the resume once more.
                        if resolved == 2 && host == Host::LeavesBefore {
                            frames.close();
                        }
                        let answer = HostFrame::ResolvedPath {
                            request_id,
                            canonical: path,
                            exists: true,
                            is_dir: true,
                        };
                        state.hub.probe_reply("host", socket.conn_id, answer);
                    }
                    CollectorFrame::ResumeSession { request_id, .. } => {
                        if host == Host::Refuses {
                            let failed = SessionBody::StartFailed {
                                request_id: request_id.clone(),
                                code: "start_failed".into(),
                                message: "no".into(),
                            };
                            ingest(&state, &failed);
                            state.hub.reject_start(
                                socket.conn_id,
                                "session",
                                &request_id,
                                "start_failed".into(),
                                "no".into(),
                            );
                        } else {
                            state.hub.unregister("host", socket.conn_id);
                        }
                    }
                    _ => {}
                }
            }
        });
    }

    /// The host had the resume and went away, so nobody knows what became of it.
    async fn unknown_resume(state: &AppState) -> String {
        reset_passed(state);
        sql(state, "UPDATE sessions SET lifecycle='parked'");
        connect(state, Host::LeavesAfter);
        work(state).await;
        assert_eq!(lifecycle(state), "starting");
        assert_eq!(verdicts(state), waiting());
        let conn = state.store.conn();
        let sql = "SELECT request_id FROM external_operations WHERE digest='continuation'";
        conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    #[tokio::test]
    async fn a_resume_is_tried_again_only_when_the_host_never_had_it() {
        for host in [Host::LeavesBefore, Host::LeavesAfter, Host::Refuses] {
            let (_dir, state, identity, first) = limited();
            if host == Host::LeavesAfter {
                unknown_resume(&state).await;
                // Back without the session: it never started.
                state.store.reconcile_host("host", &[]).unwrap();
            } else {
                reset_passed(&state);
                sql(&state, "UPDATE sessions SET lifecycle='parked'");
                connect(&state, host);
                work(&state).await;
            }
            if host == Host::LeavesBefore {
                state.store.settle_external_continuations().unwrap();
                assert_eq!(lifecycle(&state), "parked");
                assert_eq!(verdicts(&state), waiting());
                let pending = state.store.external_pending().unwrap();
                assert!(matches!(
                    resume(&state, &pending[0].0),
                    crate::store::ResumeRequest::Starting { .. }
                ));
                continue;
            }
            assert_eq!(lifecycle(&state), "failed");
            assert!(state.store.external_pending().unwrap().is_empty(), "{host:?}");
            state.store.settle_external_continuations().unwrap();
            assert_eq!(verdicts(&state), vec![("failed".into(), Some("resume_failed".into()))]);
            let link = receipt(&state, &identity, &first)["result"]["continuation"].clone();
            assert_eq!(
                (&link["state"], &link["code"]),
                (&json!("failed"), &json!("resume_failed"))
            );
        }
    }

    #[tokio::test]
    async fn a_late_start_lets_it_go_on_as_long_as_it_has_not_ended() {
        let (_dir, state, ..) = limited();
        let request = unknown_resume(&state).await;
        state.store.reconcile_host("host", &[]).unwrap();
        ingest(&state, &SessionBody::session_started(request, "agent"));
        assert_eq!(lifecycle(&state), "active");
        state.store.settle_external_continuations().unwrap();
        assert_eq!(verdicts(&state), waiting());
        assert_eq!(state.store.external_pending().unwrap().len(), 1);
    }

    /// Whoever resumes the session starts something new. What ended the last
    /// attempt is gone with it, so the continuation ends there, not at the
    /// worker's next pass.
    #[tokio::test]
    async fn a_resume_by_anybody_ends_one_whose_session_had_failed_or_closed() {
        for (by_client, closed) in [(false, false), (true, false), (false, true)] {
            let (_dir, state, identity, _) = limited();
            let first = unknown_resume(&state).await;
            state.store.reconcile_host("host", &[]).unwrap();
            assert_eq!(lifecycle(&state), "failed");
            if closed {
                sql(&state, "UPDATE sessions SET lifecycle='closed',failure_reason=NULL");
            }
            assert_eq!(verdicts(&state), waiting(), "the pass has not run yet");
            let command = by_client.then(|| {
                let args = json!({"request_key":"resume","session_id":"session"});
                let store = &state.store;
                let own = store
                    .external_admit(&identity, "session_resume", "resume", &args)
                    .unwrap();
                let pending = store.external_pending().unwrap();
                let own = pending
                    .into_iter()
                    .find(|(command, _)| command.operation_id == own.operation_id);
                own.unwrap().0
            });
            let context = crate::store::McpContext::NONE;
            let resumed = state
                .store
                .request_resume_authorized("session", &hat(&state), context, command.as_ref())
                .unwrap();
            let crate::store::ResumeRequest::Starting { mcp, .. } = resumed else {
                panic!("not starting")
            };
            assert_ne!(mcp.request_id(), first);
            ingest(&state, &SessionBody::session_started(mcp.request_id(), "agent"));
            assert_eq!(lifecycle(&state), "active");
            let ended = if closed {
                cancelled("session_closed")
            } else {
                vec![("failed".into(), Some("resume_failed".into()))]
            };
            assert_eq!(verdicts(&state), ended, "by the client: {by_client}");
        }
        // A parked session is resumed as it was: the continuation goes on.
        let (_dir, state, ..) = limited();
        sql(&state, "UPDATE sessions SET lifecycle='parked'");
        let context = crate::store::McpContext::NONE;
        let resumed = state
            .store
            .request_resume_authorized("session", &hat(&state), context, None);
        assert!(matches!(resumed.unwrap(), crate::store::ResumeRequest::Starting { .. }));
        assert_eq!(verdicts(&state), waiting());
    }

    /// A failed session holds no place among the client's live ones, and a
    /// parked one does: only from `parked` can a resume not exceed the capacity.
    #[test]
    fn a_failed_session_is_never_resumed_for_it() {
        for reason in ["start_not_delivered", "host_offline", "adapter_exited"] {
            let (dir, state, ..) = limited();
            reset_passed(&state);
            let (command, _) = state.store.external_pending().unwrap().remove(0);
            sql(
                &state,
                &format!("UPDATE sessions SET lifecycle='failed',failure_reason='{reason}'"),
            );
            let context = crate::store::McpContext::NONE;
            let refused = state
                .store
                .request_resume_authorized("session", &hat(&state), context, Some(&command));
            assert_eq!(refused.err().unwrap().to_string(), "resume_failed", "{reason}");
            assert_eq!(lifecycle(&state), "failed");
            assert!(reopened(&dir).external_pending().unwrap().is_empty(), "{reason}");
        }
    }

    #[tokio::test]
    async fn a_resume_withdrawn_before_the_handoff_leaves_the_session_parked() {
        for crash in [false, true] {
            let (dir, state, ..) = limited();
            reset_passed(&state);
            sql(&state, "UPDATE sessions SET lifecycle='parked'");
            let (command, _) = state.store.external_pending().unwrap().remove(0);
            assert!(matches!(
                resume(&state, &command),
                crate::store::ResumeRequest::Starting { .. }
            ));
            if crash {
                reopened(&dir);
                assert_eq!(verdicts(&state), waiting());
            } else {
                switch(&state, false);
                let never = async { panic!("must not be sent") };
                let sent = crate::external_control::guarded_request(&state, Some(&command), "resume", "request", never);
                assert!(sent.await.is_err());
                assert_eq!(verdicts(&state), cancelled("auto_continue_off"));
            }
            assert_eq!(lifecycle(&state), "parked", "crash: {crash}");
        }
    }

    /// The pass over everything that waits is the worker's, every few seconds.
    #[test]
    fn the_quick_tick_leaves_waiting_ones_alone() {
        for change in [
            "UPDATE external_clients SET expires_at=1",
            "UPDATE sessions SET lifecycle='closed'",
        ] {
            let (_dir, state, identity, _) = limited();
            // Something else to settle, so that the tick has work.
            let args = json!({"session_id":"session","request_key":"other"});
            let store = &state.store;
            store
                .external_admit(&identity, "session_archive", "other", &args)
                .unwrap();
            sql(&state, change);
            store.external_settle_operations().unwrap();
            assert_eq!(verdicts(&state), waiting(), "{change}");
            store.settle_external_continuations().unwrap();
            assert_ne!(verdicts(&state), waiting(), "{change}");
        }
    }

    /// The worker makes that pass at its start, long before the reset.
    #[tokio::test]
    async fn the_worker_withdraws_one_that_lost_its_grant_before_the_reset() {
        let (_dir, state, ..) = limited();
        sql(&state, "UPDATE external_clients SET expires_at=1");
        crate::external_control::after_startup(&state);
        let withdrawn = tokio::time::timeout(std::time::Duration::from_secs(8), async {
            while verdicts(&state) == waiting() {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        });
        withdrawn.await.unwrap();
        state.shutdown.cancel();
        assert_eq!(verdicts(&state), cancelled("grant_changed"));
    }

    /// Another session on `host` whose continuation is like the first one's.
    fn one_more(state: &AppState, host: &str, id: &str) {
        let store = &state.store;
        store
            .create_session(id, host, "fake", "/project", &hat(state), None)
            .unwrap();
        store
            .ingest(id, 1, &SessionBody::session_started("start", format!("agent-{id}")))
            .unwrap();
        store
            .conn()
            .execute(
                "INSERT INTO external_operations(owner_id,id,client_id,revision,request_key_hash,digest,tool,session_id,state,args,created_at,target_hat_id,result)
                 SELECT owner_id,?1,client_id,revision,'continuation:'||?1,digest,tool,?1,state,json_set(args,'$.session_id',?1),created_at,target_hat_id,
                     json_set(result,'$.continues.turn_id',?1)
                 FROM external_operations WHERE digest='continuation' AND session_id='session'",
                [id],
            )
            .unwrap();
    }

    /// A second host in the same hat, that the client may use too.
    fn second_host(state: &AppState) {
        let enrollment = hennery_kernel::hosts::Enrollment {
            public_key: "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c".into(),
            name: "second".into(),
            platform: "test".into(),
            host_version: "test".into(),
        };
        state.hosts.register("second", &enrollment, 0).unwrap();
        for change in [
            "UPDATE hosts SET default_hat_id=(SELECT default_hat_id FROM hosts WHERE id='host')",
            "INSERT INTO external_client_roots(owner_id,client_id,host_id,root)
             SELECT owner_id,client_id,'second',root FROM external_client_roots",
        ] {
            sql(state, change);
        }
    }

    /// Another client: the first may be at its bound of 32 operations.
    fn other_client(state: &AppState) -> ExternalIdentity {
        let client = crate::external_clients::NewClient {
            scope: None,
            label: "other".into(),
            hat_id: hat(state),
            roots: vec![crate::external_clients::RootGrant {
                host_id: "host".into(),
                root: "/project".into(),
            }],
            read_metadata: true,
            read_transcript: false,
            control_sessions: true,
            existing_sessions: true,
            session_capacity: None,
            expires_in_days: 1,
            never_expires: false,
            inbox_worker: false,
            read_events: false,
        };
        let (_, token) = state.store.issue_external_client(&client).unwrap();
        state.store.authenticate_external(&token).unwrap().unwrap()
    }

    /// Whether the worker takes an operation of `client` within `limit`.
    async fn served(state: &AppState, client: &ExternalIdentity, key: &str, limit: std::time::Duration) -> bool {
        let args = json!({"session_id":"session","request_key":key});
        let operation = state
            .store
            .external_admit(client, "session_archive", key, &args)
            .unwrap();
        let taken = tokio::time::timeout(limit, async {
            while receipt(state, client, &operation.operation_id)["state"] == "queued" {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        });
        taken.await.is_ok()
    }

    /// The worker takes 32 operations at a time, four at once.
    #[tokio::test]
    async fn waiting_for_hosts_does_not_hold_up_another_client() {
        use hennery_proto::frames::{AgentIsolation, Capabilities};
        for connected in [false, true] {
            let (_dir, state, ..) = limited();
            if connected {
                // Ready, but it cannot resolve a path.
                let (mailbox, _) = tokio::sync::mpsc::unbounded_channel();
                let socket = state
                    .hub
                    .register("host", mailbox, Capabilities(vec![]), AgentIsolation::default())
                    .unwrap();
                state.hub.mark_ready("host", socket.conn_id);
            }
            for n in 1..40 {
                one_more(&state, "host", &format!("s{n}"));
            }
            reset_passed(&state);
            let other = other_client(&state);
            crate::external_control::after_startup(&state);
            let answered = served(&state, &other, "other", std::time::Duration::from_secs(4)).await;
            state.shutdown.cancel();
            assert!(answered, "host connected: {connected}");
            assert!(verdicts(&state).iter().all(|(state, _)| state == "queued"));
        }
    }

    /// A connected host that takes the question about a path and never answers.
    #[tokio::test]
    async fn a_silent_host_holds_up_neither_clients_nor_another_host() {
        use hennery_proto::frames::{AgentIsolation, Capabilities, Capability, CollectorFrame, HostFrame};
        use std::sync::atomic::{AtomicUsize, Ordering};
        let timeout = std::time::Duration::from_secs(2);
        let (_dir, mut state, ..) = limited();
        state.probe_timeout = timeout;
        for n in 1..8 {
            one_more(&state, "host", &format!("s{n}"));
        }
        second_host(&state);
        one_more(&state, "second", "healthy");
        reset_passed(&state);
        let asked = std::sync::Arc::new(AtomicUsize::new(0));
        for host in ["host", "second"] {
            let (mailbox, mut frames) = tokio::sync::mpsc::unbounded_channel();
            let capabilities = Capabilities(vec![Capability::ResolvePath]);
            let socket = state
                .hub
                .register(host, mailbox, capabilities, AgentIsolation::default())
                .unwrap();
            state.hub.mark_ready(host, socket.conn_id);
            let (state, asked) = (state.clone(), asked.clone());
            tokio::spawn(async move {
                while let Some(frame) = frames.recv().await {
                    let CollectorFrame::ResolvePath { request_id, path } = frame else {
                        continue;
                    };
                    if host == "host" {
                        asked.fetch_add(1, Ordering::SeqCst);
                        continue;
                    }
                    let answer = HostFrame::ResolvedPath {
                        request_id,
                        canonical: path,
                        exists: true,
                        is_dir: true,
                    };
                    state.hub.probe_reply(host, socket.conn_id, answer);
                }
            });
        }
        let other = other_client(&state);
        let started = std::time::Instant::now();
        crate::external_control::after_startup(&state);
        while asked.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        // While it is silent, and after its first timeout too.
        let mut key = 0;
        while started.elapsed() < timeout * 2 {
            key += 1;
            assert!(
                served(&state, &other, &format!("other-{key}"), timeout / 2).await,
                "{key}"
            );
            if key == 1 {
                let sent = "SELECT state<>'queued' FROM external_operations WHERE id='healthy'";
                while !state.store.conn().query_row(sent, [], |r| r.get::<_, bool>(0)).unwrap() {
                    assert!(started.elapsed() < timeout, "it waits for the silent host");
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
        state.shutdown.cancel();
        assert_eq!(asked.load(Ordering::SeqCst), 1, "one at a time, and not again at once");
        let waiting = "SELECT count(*) FROM external_operations WHERE digest='continuation' AND state='queued'";
        let waiting: i64 = state.store.conn().query_row(waiting, [], |r| r.get(0)).unwrap();
        assert_eq!(waiting, 8);
    }

    #[tokio::test]
    async fn a_host_that_was_silent_is_asked_later_and_after_the_others() {
        use hennery_proto::frames::{AgentIsolation, Capabilities};
        let (_dir, state, ..) = limited();
        one_more(&state, "host", "same");
        second_host(&state);
        one_more(&state, "second", "healthy");
        reset_passed(&state);
        let mut mailboxes = Vec::new();
        for host in ["host", "second"] {
            let (mailbox, frames) = tokio::sync::mpsc::unbounded_channel();
            mailboxes.push(frames);
            let socket = state
                .hub
                .register(host, mailbox, Capabilities(vec![]), AgentIsolation::default())
                .unwrap();
            state.hub.mark_ready(host, socket.conn_id);
        }
        let ready = || -> Vec<String> {
            let ready = crate::external_control::ready_continuations(&state).unwrap();
            ready.into_iter().map(|(command, ..)| command.session_id).collect()
        };
        assert_eq!(ready(), ["session", "healthy"], "one of a host, oldest first");
        let runtime = &state.external_commands;
        runtime.silent("host", std::time::Duration::from_secs(60));
        assert_eq!(ready(), ["healthy"]);
        runtime.silent("host", std::time::Duration::ZERO);
        assert_eq!(ready(), ["healthy", "session"]);
    }

    #[test]
    fn a_new_prompt_takes_its_place_at_the_client_s_limit_too() {
        let (_dir, state, identity, _) = limited();
        state.store.external_settle_operations().unwrap();
        let fill = |id: &str| {
            state.store.conn().execute(
                "INSERT INTO external_operations(owner_id,id,client_id,revision,request_key_hash,digest,tool,session_id,state,args,created_at)
                 VALUES(?1,?2,?3,1,?2,'x','session_update','elsewhere','queued','{}',0)",
                params![state.store.owner_id(), id, identity.client.client_id],
            )
            .unwrap();
        };
        for n in 1..crate::external_control_store::PENDING_OPERATION_LIMIT {
            fill(&format!("busy-{n}"));
        }
        let args = json!({"request_key":"close","session_id":"session"});
        let refused = state.store.external_admit(&identity, "session_close", "close", &args);
        assert_eq!(refused.unwrap_err().to_string(), "operation_limit");
        assert_eq!(verdicts(&state), waiting());
        prompt(&state, &identity, "newer");
        assert_eq!(verdicts(&state), cancelled("superseded"));
        // A refused prompt replaces nothing.
        let (_dir, state, identity, _) = limited();
        state.store.external_settle_operations().unwrap();
        for n in 0..crate::external_control_store::PENDING_OPERATION_LIMIT {
            state.store.conn().execute(
                "INSERT INTO external_operations(owner_id,id,client_id,revision,request_key_hash,digest,tool,session_id,state,args,created_at)
                 VALUES(?1,?2,?3,1,?2,'x','session_update','elsewhere','queued','{}',0)",
                params![state.store.owner_id(), format!("busy-{n}"), identity.client.client_id],
            )
            .unwrap();
        }
        let args = json!({"request_key":"newer","session_id":"session","text":"newer"});
        let refused = state.store.external_admit(&identity, "session_prompt", "newer", &args);
        assert_eq!(refused.unwrap_err().to_string(), "operation_limit");
        assert_eq!(verdicts(&state), waiting());
    }
}
