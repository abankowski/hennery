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
/// or `<agent>:<label>` for an account without an email. `None` for a
/// report that names no account.
pub fn account_key(agent: &str, account: Option<&AgentAccount>) -> Option<String> {
    let account = account?;
    let key = match &account.email {
        Some(email) => email.trim().to_lowercase(),
        None => account.label.trim().to_string(),
    };
    (!key.is_empty()).then(|| format!("{agent}:{key}"))
}

/// The fullest meter of some pools, in percent: an exceeded meter counts
/// as full. `None` when no meter has a percentage.
fn fullest(pools: &[QuotaPool]) -> Option<f64> {
    pools
        .iter()
        .flat_map(|p| p.meters.iter())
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
            session_id: row.session_id.clone(),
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
    accounts.sort_by(|a, b| {
        let fa = fullest(&a.pools);
        let fb = fullest(&b.pools);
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
        assert_eq!(fullest(&exceeded.pools), Some(100.0));
        assert_eq!(fullest(&report("A", None, None).pools), None);
        let rows = [
            row("s1", "h", "x", "claude", report("Low", Some("a@x"), Some(10.0)), "2"),
            row("s2", "h", "y", "claude", exceeded, "1"),
        ];
        let usage = compose(&rows, &[], "now".into());
        assert_eq!(usage.accounts[0].account.label, "A");
    }
}
