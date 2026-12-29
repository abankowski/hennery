//! One host, one session and one client that may control it, for unit tests.
use crate::{
    AppState,
    external_clients::{ExternalIdentity, NewClient, RootGrant},
    store::Store,
};
use hennery_kernel::{
    hosts::{Enrollment, Hosts},
    operator::Operator,
};
use hennery_proto::frames::SessionBody;

pub(crate) fn world() -> (tempfile::TempDir, AppState, ExternalIdentity) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("db");
    let hosts = Hosts::open(&db).unwrap();
    hosts
        .register(
            "host",
            &Enrollment {
                public_key: "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a".into(),
                name: "test".into(),
                platform: "test".into(),
                host_version: "test".into(),
            },
            0,
        )
        .unwrap();
    let hat = hosts.host("host").unwrap().unwrap().default_hat_id;
    let state = AppState::new(Store::open(&db).unwrap(), hosts, Operator::open(&db).unwrap());
    state
        .store
        .create_session("session", "host", "fake", "/project", &hat, None)
        .unwrap();
    state
        .store
        .ingest("session", 1, &SessionBody::session_started("start", "agent"))
        .unwrap();
    let (_, token) = state
        .store
        .issue_external_client(&NewClient {
            scope: None,
            label: "test".into(),
            hat_id: hat,
            roots: vec![RootGrant {
                host_id: "host".into(),
                root: "/project".into(),
            }],
            read_metadata: true,
            read_transcript: true,
            control_sessions: true,
            existing_sessions: true,
            session_capacity: None,
            expires_in_days: 1,
            never_expires: false,
            inbox_worker: false,
            read_events: false,
        })
        .unwrap();
    let identity = state.store.authenticate_external(&token).unwrap().unwrap();
    (dir, state, identity)
}
