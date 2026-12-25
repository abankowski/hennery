//! Usage per account (redesign 2026-12 §8, §11.8): `GET /api/usage/accounts`
//! puts together the latest `quota_status` report of each session into one
//! card per account, the hats that bill it, and which account each hat's
//! sessions of each agent use on each host.
use crate::AppState;
use axum::Json;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use hennery_kernel::hosts::HostRecord;
use hennery_proto::frames::Capability;
use hennery_proto::usage::{AccountHat, AccountUsage, AgentAccount, HatAccount, QuotaPool, QuotaReport, UsageAccounts};
use std::collections::BTreeMap;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// A session's latest report with where it ran (`Store::quota_rows`).
#[derive(Debug, Clone)]
pub struct QuotaRow {
    pub session_id: String,
    pub hat_id: String,
    pub host_id: String,
    pub agent: String,
    /// `account_key(agent, report.account)`, as stored.
    pub account_key: Option<String>,
    pub report: QuotaReport,
    /// When the collector took it.
    pub reported_at: String,
}

/// The id that joins reports of one account: `<agent>:<email>` lowercased,
/// or `<agent>:<label>` for an account without an email, with
/// `|<organization>` after it when the adapter names one (one e-mail can
/// hold a plan in each organization, each with its own limits). `None`
/// for a report that names no account. Rows keep the key they were stored
/// with, but `Store::quota_rows` computes it again from the report, so a
/// row stored before the organization was part of it joins the right
/// account.
pub fn account_key(agent: &str, account: Option<&AgentAccount>) -> Option<String> {
    let account = account?;
    let key = match &account.email {
        Some(email) => email.trim().to_lowercase(),
        None => account.label.trim().to_string(),
    };
    if key.is_empty() {
        return None;
    }
    let organization = account
        .organization
        .as_deref()
        .map(|o| o.trim().to_lowercase())
        .filter(|o| !o.is_empty());
    Some(match organization {
        Some(org) => format!("{agent}:{key}|{org}"),
        None => format!("{agent}:{key}"),
    })
}

/// Whether a meter's reset has passed: its reading is from before the
/// limit renewed, so it says nothing about the account now. A reset time
/// that does not parse never counts as passed.
pub fn renewed(meter: &hennery_proto::usage::QuotaMeter, now: Option<OffsetDateTime>) -> bool {
    match (meter.resets_at.as_deref(), now) {
        (Some(at), Some(now)) => OffsetDateTime::parse(at, &Rfc3339).is_ok_and(|at| at < now),
        _ => false,
    }
}

/// The fullest meter of some pools, in percent: an exceeded meter counts
/// as full; one whose reset has passed does not count. `None` when no
/// meter has a current percentage.
fn fullest(pools: &[QuotaPool], now: Option<OffsetDateTime>) -> Option<f64> {
    pools
        .iter()
        .flat_map(|p| p.meters.iter())
        .filter(|m| !renewed(m, now))
        .filter_map(|m| {
            let exceeded = m.status.as_deref() == Some("exceeded");
            m.used_percent
                .map(|p| if exceeded { p.max(100.0) } else { p })
                .or(exceeded.then_some(100.0))
        })
        .fold(None, |best: Option<f64>, p| Some(best.map_or(p, |b| b.max(p))))
}

/// The answer, from the rows newest first: the latest row of each hat,
/// host and agent names that hat's account; each account's card is its
/// newest row; cards are closest to a limit first, then by label.
pub fn compose(rows: &[QuotaRow], hosts: &[HostRecord], generated_at: String) -> UsageAccounts {
    let mut hats: Vec<HatAccount> = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for row in rows {
        if !seen.insert((row.hat_id.clone(), row.host_id.clone(), row.agent.clone())) {
            continue;
        }
        hats.push(HatAccount {
            hat_id: row.hat_id.clone(),
            host_id: row.host_id.clone(),
            agent: row.agent.clone(),
            account_id: row.account_key.clone(),
            session_id: Some(row.session_id.clone()),
            observed_at: Some(row.reported_at.clone()),
        });
    }
    let mut accounts: BTreeMap<&str, AccountUsage> = BTreeMap::new();
    for row in rows {
        let (Some(key), Some(account)) = (row.account_key.as_deref(), row.report.account.as_ref()) else {
            continue;
        };
        accounts.entry(key).or_insert_with(|| AccountUsage {
            id: key.to_string(),
            agent: row.agent.clone(),
            account: account.clone(),
            pools: row.report.pools.clone(),
            reported_at: row.reported_at.clone(),
            hats: Vec::new(),
        });
    }
    for hat in &hats {
        let Some(account) = hat.account_id.as_deref().and_then(|id| accounts.get_mut(id)) else {
            continue;
        };
        match account.hats.iter_mut().find(|h| h.hat_id == hat.hat_id) {
            Some(known) => {
                if !known.host_ids.contains(&hat.host_id) {
                    known.host_ids.push(hat.host_id.clone());
                }
            }
            None => account.hats.push(AccountHat {
                hat_id: hat.hat_id.clone(),
                host_ids: vec![hat.host_id.clone()],
            }),
        }
    }
    let mut accounts: Vec<AccountUsage> = accounts.into_values().collect();
    let now = OffsetDateTime::parse(&generated_at, &Rfc3339).ok();
    accounts.sort_by(|a, b| {
        let fa = fullest(&a.pools, now);
        let fb = fullest(&b.pools, now);
        fb.partial_cmp(&fa)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.account.label.cmp(&b.account.label))
            .then_with(|| a.id.cmp(&b.id))
    });
    hats.sort_by(|a, b| (&a.hat_id, &a.host_id, &a.agent).cmp(&(&b.hat_id, &b.host_id, &b.agent)));
    let hosts_without_quota = hosts
        .iter()
        .filter(|h| h.revoked_at.is_none() && !h.capabilities.has(Capability::UnstableQuota))
        .map(|h| h.id.clone())
        .collect();
    UsageAccounts {
        accounts,
        hats,
        hosts_without_quota,
        generated_at,
        reads: Vec::new(),
    }
}

/// `GET /api/usage/accounts`.
pub async fn accounts(State(state): State<AppState>) -> Response {
    let hosts = match state.hosts.list() {
        Ok(hosts) => hosts,
        Err(err) => return crate::api::internal(err),
    };
    match state.store.quota_rows() {
        Ok(rows) => Json(compose(&rows, &hosts, crate::store::now())).into_response(),
        Err(err) => crate::api::internal(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hennery_proto::usage::QuotaMeter;

    fn report(label: &str, email: Option<&str>, percent: Option<f64>) -> QuotaReport {
        QuotaReport {
            account: Some(AgentAccount {
                label: label.into(),
                email: email.map(str::to_string),
                ..Default::default()
            }),
            pools: vec![QuotaPool {
                pool_id: "plan".into(),
                meters: vec![QuotaMeter {
                    meter_id: "five_hour".into(),
                    used_percent: percent,
                    ..Default::default()
                }],
                ..Default::default()
            }],
            observed_at: "t".into(),
        }
    }
    fn row(session: &str, hat: &str, host: &str, agent: &str, report: QuotaReport, at: &str) -> QuotaRow {
        QuotaRow {
            session_id: session.into(),
            hat_id: hat.into(),
            host_id: host.into(),
            agent: agent.into(),
            account_key: account_key(agent, report.account.as_ref()),
            report,
            reported_at: at.into(),
        }
    }

    #[test]
    fn the_key_is_the_lowercased_email_else_the_label() {
        let me = AgentAccount {
            label: "Claude Max".into(),
            email: Some(" Me@Example.com ".into()),
            ..Default::default()
        };
        assert_eq!(
            account_key("claude", Some(&me)).as_deref(),
            Some("claude:me@example.com")
        );
        let anonymous = AgentAccount {
            label: "ChatGPT Plus".into(),
            ..Default::default()
        };
        assert_eq!(
            account_key("codex", Some(&anonymous)).as_deref(),
            Some("codex:ChatGPT Plus")
        );
        assert_eq!(account_key("codex", None), None);
    }

    #[test]
    fn the_key_tells_one_emails_organizations_apart() {
        let personal = AgentAccount {
            label: "Claude Max".into(),
            email: Some("me@example.com".into()),
            ..Default::default()
        };
        let work = AgentAccount {
            organization: Some(" Acme ".into()),
            ..personal.clone()
        };
        assert_eq!(
            account_key("claude", Some(&work)).as_deref(),
            Some("claude:me@example.com|acme")
        );
        assert_ne!(
            account_key("claude", Some(&work)),
            account_key("claude", Some(&personal))
        );
        let mut at_work = report("Claude Team", Some("me@example.com"), Some(70.0));
        at_work.account.as_mut().unwrap().organization = Some("Acme".into());
        let rows = [
            row("s2", "hat-b", "dev-box", "claude", at_work, "2"),
            row(
                "s1",
                "hat-a",
                "dev-box",
                "claude",
                report("Claude Max", Some("me@example.com"), Some(20.0)),
                "1",
            ),
        ];
        let usage = compose(&rows, &[], "now".into());
        let ids: Vec<&str> = usage.accounts.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["claude:me@example.com|acme", "claude:me@example.com"]);
        assert_eq!(usage.accounts[0].hats[0].hat_id, "hat-b");
        assert_eq!(usage.accounts[1].hats[0].hat_id, "hat-a");
    }

    /// A row stored before the organization was part of the key (or under
    /// any older key) is served under the key as made now.
    #[test]
    fn a_stored_row_is_served_under_the_key_as_made_now() {
        use hennery_proto::frames::SessionBody;
        let store = crate::store::Store::open_in_memory().unwrap();
        store.create_session("s1", "h1", "fake", "/tmp", "hat-1", None).unwrap();
        store
            .ingest("s1", 1, &SessionBody::session_started("r0", "a1"))
            .unwrap();
        let mut at_work = report("Claude Team", Some("me@example.com"), Some(70.0));
        at_work.account.as_mut().unwrap().organization = Some("Acme".into());
        at_work.observed_at = "2026-12-22T10:00:00Z".into();
        store
            .ingest("s1", 2, &SessionBody::QuotaStatus { report: at_work })
            .unwrap();
        store
            .conn()
            .execute(
                "UPDATE quota_reports SET account_key = 'fake:me@example.com' WHERE session_id = 's1'",
                [],
            )
            .unwrap();
        let rows = store.quota_rows().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].account_key.as_deref(), Some("fake:me@example.com|acme"));
    }

    #[test]
    fn a_meter_past_its_reset_neither_ranks_the_card_nor_counts_as_full() {
        let now = OffsetDateTime::parse("2026-12-22T15:00:00Z", &Rfc3339).ok();
        let mut stale = report("Stale", Some("s@x"), Some(100.0));
        stale.pools[0].meters[0].status = Some("exceeded".into());
        stale.pools[0].meters[0].resets_at = Some("2026-12-22T14:00:00+01:00".into());
        assert!(renewed(&stale.pools[0].meters[0], now));
        assert!(!renewed(&stale.pools[0].meters[0], None));
        assert_eq!(fullest(&stale.pools, now), None);
        let mut soon = report("Soon", Some("n@x"), Some(100.0));
        soon.pools[0].meters[0].resets_at = Some("2026-12-22T15:00:01Z".into());
        assert!(!renewed(&soon.pools[0].meters[0], now));
        let mut odd = report("Odd", None, Some(5.0));
        odd.pools[0].meters[0].resets_at = Some("yesterday".into());
        assert!(!renewed(&odd.pools[0].meters[0], now));
        let rows = [
            row("s1", "h", "x", "claude", stale, "2026-12-22T14:30:00Z"),
            row(
                "s2",
                "h",
                "y",
                "claude",
                report("Half", Some("h@x"), Some(50.0)),
                "2026-12-22T14:20:00Z",
            ),
        ];
        let usage = compose(&rows, &[], "2026-12-22T15:00:00Z".into());
        let labels: Vec<&str> = usage.accounts.iter().map(|a| a.account.label.as_str()).collect();
        assert_eq!(labels, ["Half", "Stale"]);
    }

    #[test]
    fn cards_join_sessions_of_one_account_and_sort_the_fullest_first() {
        // Newest first, as the store lists them.
        let rows = [
            row(
                "s4",
                "hat-b",
                "studio",
                "codex",
                report("ChatGPT Plus", None, Some(12.0)),
                "2026-12-22T10:04:00Z",
            ),
            row(
                "s3",
                "hat-a",
                "dev-box",
                "claude",
                report("Claude Max", Some("me@example.com"), Some(62.0)),
                "2026-12-22T10:03:00Z",
            ),
            row(
                "s2",
                "hat-b",
                "dev-box",
                "claude",
                report("Claude Max", Some("ME@example.com"), Some(40.0)),
                "2026-12-22T10:02:00Z",
            ),
            // An older session of hat-a on dev-box with Claude: superseded.
            row(
                "s1",
                "hat-a",
                "dev-box",
                "claude",
                report("Claude Team", Some("work@example.com"), Some(99.0)),
                "2026-12-22T10:01:00Z",
            ),
            // A report with no account: the hat's row says so.
            row(
                "s0",
                "hat-c",
                "studio",
                "claude",
                QuotaReport {
                    observed_at: "t".into(),
                    ..Default::default()
                },
                "2026-12-22T10:00:00Z",
            ),
        ];
        let usage = compose(&rows, &[], "now".into());
        let ids: Vec<&str> = usage.accounts.iter().map(|a| a.id.as_str()).collect();
        // Claude Team's 99% is the fullest, even though no hat uses it now.
        assert_eq!(
            ids,
            ["claude:work@example.com", "claude:me@example.com", "codex:ChatGPT Plus"]
        );
        let max = &usage.accounts[1];
        assert_eq!(
            max.pools[0].meters[0].used_percent,
            Some(62.0),
            "the newest row's pools"
        );
        assert_eq!(max.reported_at, "2026-12-22T10:03:00Z");
        let hats: Vec<(&str, Vec<&str>)> = max
            .hats
            .iter()
            .map(|h| (h.hat_id.as_str(), h.host_ids.iter().map(String::as_str).collect()))
            .collect();
        assert_eq!(hats, [("hat-a", vec!["dev-box"]), ("hat-b", vec!["dev-box"])]);
        assert!(usage.accounts[0].hats.is_empty());
        let table: Vec<(&str, &str, &str, Option<&str>)> = usage
            .hats
            .iter()
            .map(|h| {
                (
                    h.hat_id.as_str(),
                    h.host_id.as_str(),
                    h.agent.as_str(),
                    h.account_id.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            table,
            [
                ("hat-a", "dev-box", "claude", Some("claude:me@example.com")),
                ("hat-b", "dev-box", "claude", Some("claude:me@example.com")),
                ("hat-b", "studio", "codex", Some("codex:ChatGPT Plus")),
                ("hat-c", "studio", "claude", None),
            ]
        );
        assert_eq!(usage.generated_at, "now");
    }

    #[test]
    fn an_exceeded_meter_without_a_percentage_counts_as_full() {
        let mut exceeded = report("A", None, None);
        exceeded.pools[0].meters[0].status = Some("exceeded".into());
        assert_eq!(fullest(&exceeded.pools, None), Some(100.0));
        assert_eq!(fullest(&report("A", None, None).pools, None), None);
        let rows = [
            row("s1", "h", "x", "claude", report("Low", Some("a@x"), Some(10.0)), "2"),
            row("s2", "h", "y", "claude", exceeded, "1"),
        ];
        let usage = compose(&rows, &[], "now".into());
        assert_eq!(usage.accounts[0].account.label, "A");
    }
}
