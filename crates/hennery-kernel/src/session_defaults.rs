//! Owner/hat/agent launcher preferences. All writes recheck authorization,
//! freeze and compare-and-swap revision under the same IMMEDIATE transaction.
//!
//! Two records per agent: the owner's, for all hats (redesign 2026-12 §9,
//! "All hats"), and each hat's own. What a new session gets is the chain
//! Host > All hats > hat > session: `effective_defaults` lays the hat's
//! values over the owner's, and a start fills in only what the request
//! leaves unset (`fill_defaults` in the sessions crate); the host decides
//! what neither names.
//!
//! The owner's record lives in a schema component of its own
//! (`COMPONENT`): a binary from before it opens the database as ever and
//! starts sessions from the hats' records alone, so its sessions miss the
//! "All hats" values until the newer binary is back; what it saves for a
//! hat is read by both.
use crate::{
    hosts::Hosts,
    operator::{Authenticated, STEP_UP_SECS},
    secret::unix_now,
};
use anyhow::Result;
use hennery_proto::{
    frames::{ConfigValue, SessionConfig},
    session_defaults::{HatSessionDefaults, OwnerSessionDefaults, PutHatSessionDefaults, config_value},
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

/// The schema component of the owner's record, beside the kernel's own
/// (`schema::COMPONENT`): a binary that does not know it leaves it be.
pub const COMPONENT: &str = "launcher";

/// Its migrations: the owner's values per agent, shaped like a hat's
/// (`hat_session_defaults`, kernel `schema`), with nothing to cascade from.
pub const MIGRATIONS: &[&str] = &["
    CREATE TABLE owner_session_defaults (
        owner_id TEXT NOT NULL REFERENCES owners(id),
        agent TEXT NOT NULL,
        config_json TEXT NOT NULL,
        revision INTEGER NOT NULL CHECK (revision > 0),
        PRIMARY KEY (owner_id, agent));
"];

/// JavaScript can represent every revision exactly; reserve one for increment.
pub const MAX_REVISION: i64 = 9_007_199_254_740_990;

#[derive(Debug, PartialEq)]
pub enum DefaultsChange {
    Done(HatSessionDefaults),
    NotFound,
    Purging,
    Changed,
    StepUpRequired,
    Invalid,
}

/// The outcome of `Hosts::put_owner_session_defaults`.
#[derive(Debug, PartialEq)]
pub enum OwnerDefaultsChange {
    Done(OwnerSessionDefaults),
    Changed,
    StepUpRequired,
    Invalid,
}

/// The hat's values laid over the owner's: a model, mode or axis the hat
/// sets wins, the owner's fills the rest. The protocol is a value, not an
/// option, so a hat's record that leaves it at the default (`v1`) does not
/// hide the owner's choice; one that names another preference does.
pub fn effective_defaults(hat: Option<(SessionConfig, bool)>, owner: Option<SessionConfig>) -> SessionConfig {
    let (mut out, protocol_explicit) = hat.unwrap_or_default();
    if let Some(owner) = owner {
        // A hat that names its protocol keeps it, `v1` included: the
        // record tells an explicit `v1` from none (`config_value`).
        if !protocol_explicit {
            out.protocol = owner.protocol;
        }
        if out.model.is_none() {
            out.model = owner.model;
        }
        if out.mode.is_none() {
            out.mode = owner.mode;
        }
        for (axis, value) in owner.axes {
            out.axes.entry(axis).or_insert(value);
        }
    }
    out
}

/// What a new session of `agent` in `hat` starts from, before the request's
/// own values (`effective_defaults`), read on `conn` for `owner`: the
/// sessions crate reads it inside its own transactions too.
pub fn effective_defaults_in(conn: &Connection, owner: &str, hat: &str, agent: &str) -> Result<SessionConfig> {
    let read = |sql: &str, params: &[&dyn rusqlite::ToSql]| -> Result<Option<(SessionConfig, bool)>> {
        conn.query_row(sql, params, |r| r.get::<_, String>(0))
            .optional()?
            .map(|json| stored_config(&json))
            .transpose()
    };
    let hat_values = read(
        "SELECT config_json FROM hat_session_defaults WHERE owner_id = ?1 AND hat_id = ?2 AND agent = ?3",
        &[&owner, &hat, &agent],
    )?;
    let owner_values = read(
        "SELECT config_json FROM owner_session_defaults WHERE owner_id = ?1 AND agent = ?2",
        &[&owner, &agent],
    )?;
    Ok(effective_defaults(hat_values, owner_values.map(|(config, _)| config)))
}

/// A stored record's config and whether it names its protocol: the same
/// form as on the wire (`config_value`), so a record a binary before this
/// one stored reads as before (its `v1` was never written, so not named).
fn stored_config(json: &str) -> Result<(SessionConfig, bool)> {
    Ok(hennery_proto::session_defaults::strict_config(serde_json::from_str(
        json,
    )?)?)
}

pub fn valid_id(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}

pub fn valid_defaults(agent: &str, request: &PutHatSessionDefaults) -> bool {
    valid_id(agent, 128)
        && (0..=MAX_REVISION).contains(&request.revision)
        && request.config.model.as_ref().is_none_or(|v| valid_id(v, 256))
        && request.config.mode.as_ref().is_none_or(|v| valid_id(v, 256))
        && request.config.axes.len() <= 64
        && request.config.axes.iter().all(|(id, value)| {
            valid_id(id, 256)
                && id != "model"
                && id != "mode"
                && match value {
                    ConfigValue::Bool(_) => true,
                    ConfigValue::Id(v) => valid_id(v, 256),
                }
        })
}

impl Hosts {
    /// The component's migrations, at `open`, after the kernel's own.
    pub(crate) fn migrate_launcher(conn: &mut Connection) -> Result<()> {
        crate::db::migrate_component(conn, COMPONENT, MIGRATIONS)
    }

    /// What a new session of `agent` in `hat` starts from: the hat's values
    /// over the owner's (`effective_defaults`); `None` for an unknown hat.
    pub fn effective_session_defaults(&self, hat: &str, agent: &str) -> Result<Option<SessionConfig>> {
        let conn = self.conn();
        let known: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM hats WHERE id = ?1 AND owner_id = ?2)",
            params![hat, self.owner_id()],
            |r| r.get(0),
        )?;
        if !known {
            return Ok(None);
        }
        effective_defaults_in(&conn, self.owner_id(), hat, agent).map(Some)
    }

    /// The owner's record for `agent`, for all hats; `revision` 0 and an
    /// empty config until something is saved.
    pub fn owner_session_defaults(&self, agent: &str) -> Result<OwnerSessionDefaults> {
        let conn = self.conn();
        let row: Option<(String, i64)> = conn
            .query_row(
                "SELECT config_json, revision FROM owner_session_defaults WHERE owner_id = ?1 AND agent = ?2",
                params![self.owner_id(), agent],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (config, protocol_explicit) = match &row {
            Some((json, _)) => stored_config(json)?,
            None => Default::default(),
        };
        Ok(OwnerSessionDefaults {
            agent: agent.into(),
            revision: row.as_ref().map_or(0, |(_, revision)| *revision),
            config,
            protocol_explicit,
        })
    }

    /// Replace the owner's record for `agent` from the revision read, with
    /// a fresh step-up (as `put_session_defaults`).
    pub fn put_owner_session_defaults(
        &self,
        agent: &str,
        request: &PutHatSessionDefaults,
        auth: &Authenticated,
    ) -> Result<OwnerDefaultsChange> {
        if !valid_defaults(agent, request) {
            return Ok(OwnerDefaultsChange::Invalid);
        }
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = unix_now();
        let authorized = auth.owner_id == self.owner_id()
            && tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM auth_sessions WHERE id_hash = ?1 AND owner_id = ?2
             AND expires_at > ?3 AND last_step_up_at > ?4)",
                params![auth.session_id, self.owner_id(), now, now - STEP_UP_SECS],
                |r| r.get::<_, bool>(0),
            )?;
        if !authorized {
            return Ok(OwnerDefaultsChange::StepUpRequired);
        }
        let revision: i64 = tx
            .query_row(
                "SELECT revision FROM owner_session_defaults WHERE owner_id = ?1 AND agent = ?2",
                params![self.owner_id(), agent],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        if revision != request.revision {
            return Ok(OwnerDefaultsChange::Changed);
        }
        let stored = OwnerSessionDefaults {
            agent: agent.into(),
            revision: revision + 1,
            config: request.config.clone(),
            protocol_explicit: request.protocol_explicit,
        };
        tx.execute(
            "INSERT INTO owner_session_defaults(owner_id, agent, config_json, revision) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(owner_id, agent) DO UPDATE SET config_json = excluded.config_json, revision = excluded.revision
             WHERE owner_session_defaults.owner_id = ?1",
            params![
                self.owner_id(),
                agent,
                serde_json::to_string(&config_value(&request.config, request.protocol_explicit))?,
                stored.revision
            ],
        )?;
        tx.commit()?;
        Ok(OwnerDefaultsChange::Done(stored))
    }

    pub fn session_defaults(&self, hat: &str, agent: &str) -> Result<Option<HatSessionDefaults>> {
        let conn = self.conn();
        let row: Option<(Option<String>, Option<i64>)> = conn
            .query_row(
                "SELECT d.config_json, d.revision FROM hats h
             LEFT JOIN hat_session_defaults d ON d.hat_id = h.id AND d.owner_id = h.owner_id AND d.agent = ?3
             WHERE h.id = ?1 AND h.owner_id = ?2",
                params![hat, self.owner_id(), agent],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        row.map(|(json, revision)| {
            let (config, protocol_explicit) = match json {
                Some(json) => stored_config(&json)?,
                None => Default::default(),
            };
            Ok(HatSessionDefaults {
                hat_id: hat.into(),
                agent: agent.into(),
                revision: revision.unwrap_or(0),
                config,
                protocol_explicit,
            })
        })
        .transpose()
    }

    pub fn put_session_defaults(
        &self,
        hat: &str,
        agent: &str,
        request: &PutHatSessionDefaults,
        auth: &Authenticated,
    ) -> Result<DefaultsChange> {
        if !valid_defaults(agent, request) {
            return Ok(DefaultsChange::Invalid);
        }
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = unix_now();
        let authorized = auth.owner_id == self.owner_id()
            && tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM auth_sessions WHERE id_hash = ?1 AND owner_id = ?2
             AND expires_at > ?3 AND last_step_up_at > ?4)",
                params![auth.session_id, self.owner_id(), now, now - STEP_UP_SECS],
                |r| r.get::<_, bool>(0),
            )?;
        if !authorized {
            return Ok(DefaultsChange::StepUpRequired);
        }
        let hat_state: Option<bool> = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM purged_hats p WHERE p.hat_id = h.id AND p.owner_id = ?2)
             FROM hats h WHERE h.id = ?1 AND h.owner_id = ?2",
                params![hat, self.owner_id()],
                |r| r.get(0),
            )
            .optional()?;
        match hat_state {
            None => return Ok(DefaultsChange::NotFound),
            Some(true) => return Ok(DefaultsChange::Purging),
            Some(false) => {}
        }
        let revision: i64 = tx
            .query_row(
                "SELECT revision FROM hat_session_defaults WHERE hat_id = ?1 AND owner_id = ?2 AND agent = ?3",
                params![hat, self.owner_id(), agent],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        if revision != request.revision {
            return Ok(DefaultsChange::Changed);
        }
        let stored = HatSessionDefaults {
            hat_id: hat.into(),
            agent: agent.into(),
            revision: revision + 1,
            config: request.config.clone(),
            protocol_explicit: request.protocol_explicit,
        };
        tx.execute(
            "INSERT INTO hat_session_defaults(owner_id, hat_id, agent, config_json, revision) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(owner_id, hat_id, agent) DO UPDATE SET config_json = excluded.config_json, revision = excluded.revision
             WHERE hat_session_defaults.owner_id = ?1",
            params![
                self.owner_id(),
                hat,
                agent,
                serde_json::to_string(&config_value(&request.config, request.protocol_explicit))?,
                stored.revision
            ],
        )?;
        tx.commit()?;
        Ok(DefaultsChange::Done(stored))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db, schema};
    use hennery_proto::frames::SessionConfig;
    use rusqlite::Connection;
    use std::sync::{Arc, Barrier};

    struct Fixture {
        _dir: tempfile::TempDir,
        path: std::path::PathBuf,
        hosts: Hosts,
        hat: String,
        auth: Authenticated,
    }
    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("hennery.db");
            // Upgrade the previous kernel version, then open and reopen it.
            let mut conn = Connection::open(&path).unwrap();
            conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
            db::migrate_component(
                &mut conn,
                schema::COMPONENT,
                &schema::MIGRATIONS[..schema::MIGRATIONS
                    .iter()
                    .position(|m| m.contains("mcp_source_overrides"))
                    .unwrap()],
            )
            .unwrap();
            drop(conn);
            let hosts = Hosts::open(&path).unwrap();
            let hat = hosts.hats().unwrap()[0].id.clone();
            let now = unix_now();
            hosts.conn().execute("INSERT INTO auth_sessions(id_hash, owner_id, user_agent, created_at, last_seen_at, last_step_up_at, expires_at) VALUES ('auth', ?1, 'test', ?2, ?2, ?2, ?3)", params![hosts.owner_id(), now, now+3600]).unwrap();
            let auth = Authenticated {
                session_id: "auth".into(),
                owner_id: hosts.owner_id().into(),
                last_step_up_at: Some(now),
                expires_at: now + 3600,
                slid: false,
            };
            Self {
                _dir: dir,
                path,
                hosts,
                hat,
                auth,
            }
        }
        fn put(&self, revision: i64, config: SessionConfig) -> DefaultsChange {
            self.hosts
                .put_session_defaults(
                    &self.hat,
                    "custom",
                    &PutHatSessionDefaults {
                        revision,
                        config,
                        protocol_explicit: false,
                    },
                    &self.auth,
                )
                .unwrap()
        }
    }
    fn config() -> SessionConfig {
        SessionConfig {
            protocol: Default::default(),
            cache_retention: Default::default(),
            pin_model: false,
            model: Some("model-a".into()),
            mode: Some("full".into()),
            axes: [("fast".into(), ConfigValue::Bool(false))].into(),
        }
    }

    fn owner_config() -> SessionConfig {
        SessionConfig {
            protocol: hennery_proto::frames::AcpProtocolPreference::V2V1,
            cache_retention: Default::default(),
            pin_model: false,
            model: Some("owner-model".into()),
            mode: Some("owner-mode".into()),
            axes: [
                ("fast".into(), ConfigValue::Bool(true)),
                ("effort".into(), ConfigValue::Id("high".into())),
            ]
            .into(),
        }
    }

    /// A hat's explicit `v1` is its own value: it beats the owner's
    /// protocol and survives a read as named; a hat without one takes the
    /// owner's.
    #[test]
    fn a_hats_explicit_v1_wins_over_the_owners_protocol() {
        use hennery_proto::frames::AcpProtocolPreference;
        let f = Fixture::new();
        f.hosts
            .put_owner_session_defaults(
                "custom",
                &PutHatSessionDefaults {
                    revision: 0,
                    config: owner_config(),
                    protocol_explicit: true,
                },
                &f.auth,
            )
            .unwrap();
        let put = |revision, protocol_explicit| {
            f.hosts
                .put_session_defaults(
                    &f.hat,
                    "custom",
                    &PutHatSessionDefaults {
                        revision,
                        config: SessionConfig::default(),
                        protocol_explicit,
                    },
                    &f.auth,
                )
                .unwrap()
        };
        let effective = || {
            f.hosts
                .effective_session_defaults(&f.hat, "custom")
                .unwrap()
                .unwrap()
                .protocol
        };
        assert!(matches!(put(0, false), DefaultsChange::Done(_)));
        assert_eq!(effective(), AcpProtocolPreference::V2V1);
        assert!(
            !f.hosts
                .session_defaults(&f.hat, "custom")
                .unwrap()
                .unwrap()
                .protocol_explicit
        );
        assert!(matches!(put(1, true), DefaultsChange::Done(record) if record.protocol_explicit));
        let read = f.hosts.session_defaults(&f.hat, "custom").unwrap().unwrap();
        assert!(read.protocol_explicit && read.config.protocol.is_v1());
        assert_eq!(
            serde_json::to_value(&read).unwrap()["config"],
            serde_json::json!({"protocol":"v1"})
        );
        assert_eq!(effective(), AcpProtocolPreference::V1);
        assert!(matches!(put(2, false), DefaultsChange::Done(_)));
        assert_eq!(effective(), AcpProtocolPreference::V2V1);
    }

    /// Plan 9 B: the owner's record is saved and replaced like a hat's,
    /// and what a session starts from is the hat's values over the
    /// owner's: the hat's model, mode and `fast` win, the owner's `effort`
    /// and protocol fill in; a hat with no record takes the owner's whole.
    #[test]
    fn all_hats_values_are_saved_with_a_revision_and_lie_under_each_hats_own() {
        let f = Fixture::new();
        let empty = f.hosts.owner_session_defaults("custom").unwrap();
        assert_eq!((empty.revision, empty.config.is_empty()), (0, true));
        assert_eq!(
            f.hosts.effective_session_defaults(&f.hat, "custom").unwrap().unwrap(),
            SessionConfig::default()
        );
        let put = |revision, config| {
            f.hosts
                .put_owner_session_defaults(
                    "custom",
                    &PutHatSessionDefaults {
                        revision,
                        config,
                        protocol_explicit: false,
                    },
                    &f.auth,
                )
                .unwrap()
        };
        assert!(
            matches!(put(0, owner_config()), OwnerDefaultsChange::Done(v) if v.revision == 1 && v.config == owner_config())
        );
        assert_eq!(put(0, SessionConfig::default()), OwnerDefaultsChange::Changed);
        assert_eq!(f.hosts.owner_session_defaults("custom").unwrap().config, owner_config());
        assert_eq!(f.hosts.owner_session_defaults("other").unwrap().revision, 0);
        // No hat record yet: the owner's values, whole.
        assert_eq!(
            f.hosts.effective_session_defaults(&f.hat, "custom").unwrap().unwrap(),
            owner_config()
        );
        // The hat's own values over them.
        assert!(matches!(f.put(0, config()), DefaultsChange::Done(_)));
        let effective = f.hosts.effective_session_defaults(&f.hat, "custom").unwrap().unwrap();
        assert_eq!(effective.model.as_deref(), Some("model-a"));
        assert_eq!(effective.mode.as_deref(), Some("full"));
        assert_eq!(effective.axes.get("fast"), Some(&ConfigValue::Bool(false)));
        assert_eq!(effective.axes.get("effort"), Some(&ConfigValue::Id("high".into())));
        assert_eq!(effective.protocol, hennery_proto::frames::AcpProtocolPreference::V2V1);
        // A hat that names a protocol keeps it over the owner's.
        assert!(matches!(
            f.put(
                1,
                SessionConfig {
                    protocol: hennery_proto::frames::AcpProtocolPreference::V2,
                    ..config()
                }
            ),
            DefaultsChange::Done(_)
        ));
        assert_eq!(
            f.hosts
                .effective_session_defaults(&f.hat, "custom")
                .unwrap()
                .unwrap()
                .protocol,
            hennery_proto::frames::AcpProtocolPreference::V2
        );
        assert!(
            f.hosts
                .effective_session_defaults("missing", "custom")
                .unwrap()
                .is_none()
        );
        // Reopened: the component is there, and so is the record.
        let reopened = Hosts::open(&f.path).unwrap();
        assert_eq!(reopened.owner_session_defaults("custom").unwrap().revision, 1);
        // A stale step-up refuses the write as the hat's does.
        f.hosts
            .conn()
            .execute(
                "UPDATE auth_sessions SET last_step_up_at = ?1",
                [unix_now() - STEP_UP_SECS],
            )
            .unwrap();
        assert_eq!(put(1, SessionConfig::default()), OwnerDefaultsChange::StepUpRequired);
        assert_eq!(
            put(
                1,
                SessionConfig {
                    model: Some("\u{7f}".into()),
                    ..Default::default()
                }
            ),
            OwnerDefaultsChange::Invalid
        );
    }

    #[test]
    fn upgrade_reopen_false_sparse_reset_and_revision_aba() {
        let f = Fixture::new();
        assert_eq!(f.hosts.session_defaults(&f.hat, "custom").unwrap().unwrap().revision, 0);
        assert!(matches!(f.put(0, config()), DefaultsChange::Done(v) if v.config == config() && v.revision == 1));
        let reopened = Hosts::open(&f.path).unwrap();
        assert_eq!(
            reopened.session_defaults(&f.hat, "custom").unwrap().unwrap().config,
            config()
        );
        assert!(
            matches!(f.put(1, SessionConfig::default()), DefaultsChange::Done(v) if v.revision == 2 && v.config.is_empty())
        );
        assert_eq!(f.put(0, config()), DefaultsChange::Changed);
        assert_eq!(f.hosts.session_defaults(&f.hat, "other").unwrap().unwrap().revision, 0);
    }
    #[test]
    fn ownership_freeze_cascade_and_authorization_at_write_boundary() {
        let f = Fixture::new();
        f.hosts.conn().execute_batch("INSERT INTO owners(id,created_at) VALUES ('foreign', 0); INSERT INTO hats(id,owner_id,name,colour,created_at) VALUES ('foreign-hat','foreign','Other','#64748b',0);").unwrap();
        let req = PutHatSessionDefaults {
            revision: 0,
            config: config(),
            protocol_explicit: false,
        };
        assert!(f.hosts.session_defaults("foreign-hat", "custom").unwrap().is_none());
        assert_eq!(
            f.hosts
                .put_session_defaults("foreign-hat", "custom", &req, &f.auth)
                .unwrap(),
            DefaultsChange::NotFound
        );
        assert_eq!(
            f.hosts
                .put_session_defaults("missing", "custom", &req, &f.auth)
                .unwrap(),
            DefaultsChange::NotFound
        );
        f.hosts
            .conn()
            .execute(
                "INSERT INTO purged_hats(hat_id,owner_id,purged_at) VALUES (?1,?2,0)",
                params![f.hat, f.hosts.owner_id()],
            )
            .unwrap();
        assert_eq!(f.put(0, config()), DefaultsChange::Purging);
        f.hosts
            .conn()
            .execute("DELETE FROM purged_hats WHERE hat_id = ?1", [&f.hat])
            .unwrap();
        f.hosts
            .conn()
            .execute(
                "UPDATE auth_sessions SET last_step_up_at = ?1",
                [unix_now() - STEP_UP_SECS],
            )
            .unwrap();
        assert_eq!(f.put(0, config()), DefaultsChange::StepUpRequired);
        f.hosts
            .conn()
            .execute(
                "UPDATE auth_sessions SET last_step_up_at = ?1, expires_at = ?1",
                [unix_now()],
            )
            .unwrap();
        assert_eq!(f.put(0, config()), DefaultsChange::StepUpRequired);
        f.hosts
            .conn()
            .execute("UPDATE auth_sessions SET expires_at = ?1", [unix_now() + 3600])
            .unwrap();
        assert!(matches!(f.put(0, config()), DefaultsChange::Done(_)));
        f.hosts
            .conn()
            .execute_batch("DELETE FROM settings; DELETE FROM hats;")
            .unwrap();
        let count: i64 = f
            .hosts
            .conn()
            .query_row("SELECT count(*) FROM hat_session_defaults", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
        assert!(f.hosts.session_defaults(&f.hat, "custom").unwrap().is_none());
    }
    #[test]
    fn only_one_revision_racer_replaces_the_record() {
        let f = Fixture::new();
        let barrier = Arc::new(Barrier::new(2));
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..2)
                .map(|_| {
                    let barrier = barrier.clone();
                    let f = &f;
                    scope.spawn(move || {
                        let hosts = Hosts::open(&f.path).unwrap();
                        barrier.wait();
                        hosts
                            .put_session_defaults(
                                &f.hat,
                                "custom",
                                &PutHatSessionDefaults {
                                    revision: 0,
                                    config: config(),
                                    protocol_explicit: false,
                                },
                                &f.auth,
                            )
                            .unwrap()
                    })
                })
                .collect();
            let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
            assert_eq!(
                results.iter().filter(|r| matches!(r, DefaultsChange::Done(_))).count(),
                1
            );
            assert_eq!(
                results.iter().filter(|r| matches!(r, DefaultsChange::Changed)).count(),
                1
            );
        });
    }
    #[test]
    fn validation_bounds_and_strict_wire_shape() {
        let mut request = PutHatSessionDefaults {
            revision: 0,
            config: config(),
            protocol_explicit: false,
        };
        assert!(valid_defaults("custom", &request));
        for agent in ["".into(), "a".repeat(129), "a\n".into()] {
            assert!(!valid_defaults(&agent, &request));
        }
        for revision in [-1, MAX_REVISION + 1] {
            request.revision = revision;
            assert!(!valid_defaults("custom", &request));
        }
        request.revision = 0;
        for model in ["".into(), "m".repeat(257), "bad\0".into()] {
            request.config.model = Some(model);
            assert!(!valid_defaults("custom", &request));
        }
        request.config = config();
        for mode in ["".into(), "m".repeat(257), "bad\n".into()] {
            let mut bad = request.clone();
            bad.config.mode = Some(mode);
            assert!(!valid_defaults("custom", &bad));
        }
        for id in ["".into(), "a".repeat(257), "bad\n".into(), "model".into()] {
            let mut bad = request.clone();
            bad.config.axes.insert(id, ConfigValue::Bool(false));
            assert!(!valid_defaults("custom", &bad));
        }
        for value in ["".into(), "v".repeat(257), "bad\n".into()] {
            let mut bad = request.clone();
            bad.config.axes.insert("custom".into(), ConfigValue::Id(value));
            assert!(!valid_defaults("custom", &bad));
        }
        let f = Fixture::new();
        assert_eq!(f.put(-1, config()), DefaultsChange::Invalid);
        request.config.axes.insert("mode".into(), ConfigValue::Bool(false));
        assert!(!valid_defaults("custom", &request));
        request.config.axes = (0..65).map(|i| (format!("a{i}"), ConfigValue::Bool(false))).collect();
        assert!(!valid_defaults("custom", &request));
        for json in [
            r#"{"revision":0,"config":{"other":true}}"#,
            r#"{"revision":0,"config":{},"other":true}"#,
            r#"{"revision":0,"config":{"axes":{"x":1}}}"#,
            r#"{"revision":0.5,"config":{}}"#,
        ] {
            assert!(serde_json::from_str::<PutHatSessionDefaults>(json).is_err());
        }
        assert!(
            serde_json::from_str::<PutHatSessionDefaults>(r#"{"revision":0,"config":{"model":null,"mode":null}}"#)
                .unwrap()
                .config
                .is_empty()
        );
    }
}
