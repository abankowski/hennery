//! Apply the displayed changes from one operator request as a single transaction.
use super::{api, config};
use crate::{AppState, store::Store};
use anyhow::{Result, ensure};
use axum::{
    Extension, Router,
    extract::{Path, State},
    handler::Handler,
    middleware,
    response::Response,
    routing::post,
};
use hennery_kernel::{auth, json::ApiJson, operator::Authenticated};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Batch {
    project: String,
    proposal_ids: Vec<String>,
}

pub(super) fn routes() -> Router<AppState> {
    Router::new().route(
        "/api/sessions/{session}/work-config-proposals/accept-batch",
        post(accept.layer(middleware::from_fn(auth::require_step_up))),
    )
}

async fn accept(
    State(state): State<AppState>,
    Path(session): Path<String>,
    Extension(operator): Extension<Authenticated>,
    ApiJson(batch): ApiJson<Batch>,
) -> Response {
    api::respond((|| {
        let mut conn = state.store.conn();
        let tx = conn.transaction()?;
        api::require_fresh(&tx, state.store.owner_id(), &operator)?;
        let result = apply(&tx, &state.store, &session, &batch)?;
        tx.commit()?;
        Ok(result)
    })())
}

fn apply(tx: &Transaction<'_>, store: &Store, session: &str, batch: &Batch) -> Result<Value> {
    let ids = &batch.proposal_ids;
    ensure!(
        (1..=32).contains(&ids.len()) && !batch.project.is_empty() && batch.project.len() <= 1024,
        "invalid"
    );
    ensure!(ids.iter().collect::<BTreeSet<_>>().len() == ids.len(), "invalid");
    ensure!(ids.iter().all(|id| uuid::Uuid::parse_str(id).is_ok()), "invalid");
    let group: Option<(String, i64, bool)> = tx
        .query_row(
            "SELECT hat_id,count(*),max(kind='categories') FROM work_config_proposals
         WHERE owner_id=?1 AND session_id=?2 AND project=?3 AND id IN (SELECT value FROM json_each(?4))
         GROUP BY hat_id,turn_id",
            params![store.owner_id(), session, batch.project, serde_json::to_string(ids)?],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let (hat, count, has_categories) = group.ok_or_else(|| anyhow::anyhow!("not_found"))?;
    ensure!(count == ids.len() as i64, "conflict");
    let initial_categories = if has_categories {
        Some(serde_json::to_value(store.ticket_categories_in(
            tx,
            &hat,
            &batch.project,
        )?)?)
    } else {
        None
    };
    for id in ids {
        config::decide_in_batch(tx, store, session, id, "accepted", initial_categories.as_ref())?;
    }
    Ok(json!({"status":"accepted","count":ids.len()}))
}

#[test]
fn work_config_batch_is_atomic_and_bound_to_the_displayed_turn_and_catalog() {
    let store = Store::open_in_memory().unwrap();
    let owner = store.owner_id();
    let hat: String = store
        .conn()
        .query_row("SELECT id FROM hats WHERE owner_id=?1", [owner], |r| r.get(0))
        .unwrap();
    store.conn().execute("INSERT INTO hosts(id,owner_id,name,public_key,platform,host_version,default_hat_id,created_at) VALUES('host',?1,'host','key','linux','test',?2,0)",params![owner,hat]).unwrap();
    assert!(
        store
            .create_session("session", "host", "codex", "/project", &hat, None)
            .unwrap()
    );
    let insert = |turn, name, expected: Value| {
        let id = uuid::Uuid::now_v7().to_string();
        let config = json!({"expected":expected,"change":{"kind":"label","action":"create","name":name}});
        store.conn().execute("INSERT INTO work_config_proposals(owner_id,hat_id,session_id,id,project,kind,config,request_key,request_hash,turn_id) VALUES(?1,?2,'session',?3,'board','categories',?4,?3,'digest',?5)",
            params![owner,hat,id,config.to_string(),turn]).unwrap();
        id
    };
    let accept = |ids: &[&String]| -> Result<Value> {
        let mut conn = store.conn();
        let tx = conn.transaction()?;
        let batch = Batch {
            project: "board".into(),
            proposal_ids: ids.iter().map(|id| (*id).clone()).collect(),
        };
        let result = apply(&tx, &store, "session", &batch)?;
        tx.commit()?;
        Ok(result)
    };
    let empty = json!({"labels":[],"milestones":[]});
    let first = insert("one", "Code", empty.clone());
    let stale = insert("one", "Old", json!({"labels":["Missing"],"milestones":[]}));
    let second = insert("one", "Docs", empty.clone());
    let unrelated = insert("other", "Next", empty);
    assert!(accept(&[&first, &unrelated]).is_err());
    assert!(accept(&[&first, &stale]).is_err());
    assert!(store.ticket_categories(&hat, "board").unwrap().labels.is_empty());
    assert_eq!(accept(&[&first, &second]).unwrap()["count"], 2);
    assert_eq!(accept(&[&first, &second]).unwrap()["count"], 2);
    assert_eq!(store.ticket_categories(&hat, "board").unwrap().labels, ["Code", "Docs"]);
    assert!(accept(&[&unrelated]).is_err());
}
