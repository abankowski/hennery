//! Built-in read-only providers. Source content is evidence for a ticket;
//! only the operator's rule grants scope for work on it.
use super::{AppState, Item, Runtime, Saved, digest, https};
use anyhow::{Context, Result, ensure};
use hennery_kernel::egress::{Method, Request, Url, header, read_capped};
use hennery_proto::github::WorkGithubRead;
use rusqlite::params;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Snapshot {
    pub items: Vec<Item>,
    pub repositories: super::Coverage,
    pub gap: Option<String>,
}
pub(super) fn failure(e: &anyhow::Error) -> &'static str {
    match e.to_string().as_str() {
        "host_github_unavailable" => "Host GitHub read failed. Check host connectivity, version and gh access.",
        "observer_host_unavailable" => "Observer host is unavailable for this hat.",
        "source_auth" => "The source rejected read access. Check the observer identity or rule credential.",
        "host_github_busy" => "The observation host is busy. Another check is scheduled.",
        "source_temporary" => "GitHub is temporarily unavailable. Another check is scheduled.",
        "source_limit" => "Source rate limit reached. The next check is scheduled.",
        "source_large" => "Source inventory exceeds one reconciliation window. Coverage is incomplete.",
        _ => "Source observation incomplete. Previously confirmed results are retained; another check is scheduled.",
    }
}
pub(super) fn repo(s: &str) -> bool {
    let mut parts = s.split('/');
    let valid = |p: &str| {
        !p.is_empty()
            && p.len() <= 100
            && p != "."
            && p != ".."
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    parts.next().is_some_and(valid) && parts.next().is_some_and(valid) && parts.next().is_none()
}
pub(super) fn object_url(u: &Url) -> Option<(String, u64, String)> {
    if u.host_str() != Some("github.com") || u.port().is_some() {
        return None;
    }
    let s = u.path().trim_matches('/').split('/').collect::<Vec<_>>();
    if s.len() != 4 || !matches!(s[2], "pull" | "issues") {
        return None;
    }
    let repository = format!("{}/{}", s[0], s[1]).to_ascii_lowercase();
    let number = s[3].parse().ok()?;
    (repo(&repository) && number > 0).then(|| (repository, number, s[2].to_string()))
}
async fn request(rt: &Runtime, url: Url, token: Option<&[u8]>, body: Option<Value>) -> Result<Value> {
    let mut req = Request::new(if body.is_some() { Method::POST } else { Method::GET }, url);
    if let Some(b) = body {
        req.headers_mut().insert(
            header::CONTENT_TYPE,
            header::HeaderValue::from_static("application/json"),
        );
        *req.body_mut() = Some(b.to_string().into());
    }
    if let Some(token) = token {
        let token = std::str::from_utf8(token)?;
        let mut v = header::HeaderValue::from_str(&format!("Bearer {token}"))?;
        v.set_sensitive(true);
        req.headers_mut().insert(header::AUTHORIZATION, v);
    }
    let resp = rt.client(false).send(req).await?;
    match resp.status().as_u16() {
        403 if resp.headers().get("x-ratelimit-remaining").is_some_and(|v| v == "0") => anyhow::bail!("source_limit"),
        401 | 403 => anyhow::bail!("source_auth"),
        429 => anyhow::bail!("source_limit"),
        502..=504 => anyhow::bail!("source_temporary"),
        200 => {}
        _ => anyhow::bail!("source_unavailable"),
    }
    Ok(serde_json::from_slice(&read_capped(resp, 2 * 1024 * 1024).await?)?)
}
#[derive(Deserialize)]
struct Feed {
    items: Vec<Value>,
    complete: bool,
}
fn parse_feed(f: Feed) -> Result<Snapshot> {
    ensure!(f.items.len() <= 2000, "source_large");
    let mut objects = BTreeMap::new();
    let mut invalid = 0;
    for raw in f.items {
        let item = serde_json::from_value::<Item>(raw);
        let Ok(item) = item else {
            invalid += 1;
            continue;
        };
        let Ok(url) = super::normalized(&item.url) else {
            invalid += 1;
            continue;
        };
        if item.validate().is_err() || item.created_at <= 0 {
            invalid += 1;
            continue;
        }
        // One object identity must have one authoritative revision per scan.
        // Discard all conflicting copies, including the first one.
        match objects.entry(url) {
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert(Some(item));
            }
            std::collections::btree_map::Entry::Occupied(mut slot) => {
                slot.insert(None);
                invalid += 1;
            }
        }
    }
    let gap = if invalid > 0 {
        Some(format!(
            "Partial inventory: {invalid} invalid or duplicate records. Check the source feed."
        ))
    } else {
        (!f.complete).then(|| "Provider reports incomplete history or coverage.".into())
    };
    Ok(Snapshot {
        repositories: super::Coverage::new(),
        items: objects.into_values().flatten().collect(),
        gap,
    })
}

pub(super) async fn feed(rt: &Runtime, source: &str, token: Option<&[u8]>) -> Result<Snapshot> {
    parse_feed(serde_json::from_value(request(rt, https(source)?, token, None).await?)?)
}
fn iso(s: &Value) -> i64 {
    s.as_str()
        .and_then(|s| time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).ok())
        .map_or(0, |t| t.unix_timestamp())
}
fn body_criteria(body: &str) -> Vec<String> {
    // Import explicit acceptance criteria only; an arbitrary checklist in the
    // source's background section is not a completion contract.
    let mut section = false;
    let mut result = Vec::new();
    for line in body.lines() {
        let line = line.trim();
        if line.starts_with('#') {
            section = line
                .trim_start_matches('#')
                .trim()
                .trim_end_matches(':')
                .eq_ignore_ascii_case("Acceptance criteria");
            continue;
        }
        if section && let Some(s) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            let s = s.trim_start_matches("[ ] ").trim_start_matches("[x] ").trim();
            if !s.is_empty() {
                result.push(s.chars().take(500).collect());
            }
        }
        if result.len() == 32 {
            break;
        }
    }
    result
}
fn owned_by_bot(labels: &Value) -> Option<String> {
    labels
        .as_array()?
        .iter()
        .filter_map(|x| x["name"].as_str())
        .find(|s| s.eq_ignore_ascii_case("claude-pr-steward-watching"))
        .map(|_| "PR Steward".to_owned())
}
pub(super) async fn github_object(
    rt: &Runtime,
    state: &AppState,
    rule: Option<&Saved>,
    repository: &str,
    n: u64,
    kind: &str,
    token: Option<&[u8]>,
) -> Result<Item> {
    ensure!(repo(repository) && n > 0, "invalid_url");
    let client = GithubClient { rt, state, rule, token };
    if kind == "pull" && client.authenticated() {
        return pull_object(&client, repository, n).await;
    }
    let path = if kind == "pull" { "pulls" } else { "issues" };
    let v = if client.host().is_some() {
        let (owner, name) = repository.split_once('/').context("invalid_url")?;
        client
            .host_request(WorkGithubRead::Issue { number: n }, json!({"o":owner,"r":name}))
            .await?
    } else {
        request(
            rt,
            Url::parse(&format!("https://api.github.com/repos/{repository}/{path}/{n}"))?,
            token,
            None,
        )
        .await?
    };
    let kind = if kind == "issues" && v["pull_request"].is_object() {
        if client.authenticated() {
            return pull_object(&client, repository, n).await;
        }
        "pull"
    } else {
        kind
    };
    let title = v["title"].as_str().context("missing title")?.to_owned();
    let description = v["body"].as_str().unwrap_or("").chars().take(8000).collect::<String>();
    let criteria = body_criteria(&description);
    let rev = digest(
        &json!([
            v["updated_at"],
            v["state"],
            v["mergeable_state"],
            v["head"]["sha"],
            v["labels"]
        ])
        .to_string(),
    );
    Ok(Item {
        url: format!("https://github.com/{repository}/{kind}/{n}"),
        title,
        description,
        author: v["user"]["login"].as_str().unwrap_or("").into(),
        created_at: iso(&v["created_at"]),
        external_owner: owned_by_bot(&v["labels"]),
        criteria,
        revision: rev,
        observation: format!(
            "Source state: {}. Verify checks and approvals separately.",
            v["state"].as_str().unwrap_or("unknown")
        ),
    })
}
struct GithubClient<'a> {
    rt: &'a Runtime,
    state: &'a AppState,
    rule: Option<&'a Saved>,
    token: Option<&'a [u8]>,
}

impl GithubClient<'_> {
    fn host(&self) -> Option<&str> {
        self.rule.and_then(|r| r.rule.observer_host_id.as_deref())
    }

    fn authenticated(&self) -> bool {
        self.host().is_some() || self.token.is_some()
    }

    async fn host_request(&self, read: WorkGithubRead, vars: Value) -> Result<Value> {
        let rule = self.rule.context("invalid_rule")?;
        let host = self.host().context("invalid_rule")?;
        super::observer_access(
            &self.state.store.conn(),
            self.state.store.owner_id(),
            &rule.hat,
            Some(host),
        )?;
        self.state.hub.work_github(host, read, vars).await
    }

    async fn graphql(&self, read: WorkGithubRead, vars: Value) -> Result<Value> {
        let v = if self.host().is_some() {
            self.host_request(read, vars).await?
        } else {
            request(
                self.rt,
                Url::parse("https://api.github.com/graphql")?,
                Some(self.token.context("source_auth")?),
                Some(json!({"query":read.query(),"variables":vars})),
            )
            .await?
        };
        ensure!(v.get("errors").is_none(), "source_unavailable");
        Ok(v["data"]["repository"].clone())
    }
}
fn parse_node(repository: &str, v: &Value) -> Result<Item> {
    let n = v["number"].as_u64().context("source_unavailable")?;
    let desc = v["body"].as_str().unwrap_or("").chars().take(8000).collect::<String>();
    ensure!(
        v.pointer("/labels/pageInfo/hasNextPage") == Some(&Value::Bool(false)),
        "source_large"
    );
    let observation = format!(
        "State: {}. Merge: {}. Review: {}. Checks: {}. Head: {}. Unresolved review threads: {}.",
        v["state"].as_str().unwrap_or("unknown"),
        v["mergeStateStatus"].as_str().unwrap_or("unknown"),
        v["reviewDecision"].as_str().unwrap_or("unconfirmed"),
        v.pointer("/commits/nodes/0/commit/statusCheckRollup/state")
            .and_then(Value::as_str)
            .unwrap_or("unconfirmed"),
        v["headRefOid"].as_str().unwrap_or("unknown"),
        v["reviewThreads"]["nodes"]
            .as_array()
            .context("source_unavailable")?
            .iter()
            .filter(|n| n["isResolved"] == false)
            .count()
    );
    Ok(Item {
        url: format!("https://github.com/{repository}/pull/{n}"),
        title: v["title"].as_str().context("source_unavailable")?.into(),
        criteria: body_criteria(&desc),
        description: desc,
        created_at: iso(&v["createdAt"]).max(v.pointer("/timelineItems/nodes/0/createdAt").map_or(0, iso)),
        author: v["author"]["login"].as_str().unwrap_or("").into(),
        external_owner: owned_by_bot(&v["labels"]["nodes"]),
        revision: digest(&v.to_string()),
        observation,
    })
}
async fn with_threads(client: &GithubClient<'_>, repository: &str, node: &Value) -> Result<Item> {
    let (owner, name) = repository.split_once('/').context("invalid_rule")?;
    let mut node = node.clone();
    let number = node["number"].as_u64().context("source_unavailable")?;
    let threads = &mut node["reviewThreads"];
    let mut page = threads["pageInfo"].clone();
    let all = threads["nodes"].as_array_mut().context("source_unavailable")?;
    let mut cursors = BTreeSet::new();
    while page["hasNextPage"].as_bool().context("source_unavailable")? {
        let cursor = page["endCursor"].as_str().context("source_unavailable")?;
        ensure!(cursors.insert(cursor.to_owned()), "source_unavailable");
        let repo = client
            .graphql(
                WorkGithubRead::Threads { number },
                json!({"o":owner,"r":name,"n":number,"c":cursor}),
            )
            .await?;
        let next = &repo["pullRequest"]["reviewThreads"];
        all.extend(next["nodes"].as_array().context("source_unavailable")?.iter().cloned());
        page = next["pageInfo"].clone();
    }
    parse_node(repository, &node)
}

// Use the same normalized snapshot and revision for explicit adoption and
// periodic observation. Reimporting an unchanged PR must not wake its ticket.
async fn pull_object(client: &GithubClient<'_>, repository: &str, n: u64) -> Result<Item> {
    let (owner, name) = repository.split_once('/').context("invalid_rule")?;
    let result = client
        .graphql(WorkGithubRead::Pull { number: n }, json!({"o":owner,"r":name,"n":n}))
        .await?;
    with_threads(client, repository, &result["pullRequest"]).await
}

// A transient failure on a grouped detail read gets one smaller attempt per PR.
async fn detail_nodes(client: &GithubClient<'_>, owner: &str, name: &str, numbers: &[u64]) -> Result<Vec<Value>> {
    let vars = json!({"o":owner,"r":name});
    let batch = WorkGithubRead::Tracked {
        numbers: numbers.to_vec(),
    };
    match client.graphql(batch, vars).await {
        Ok(mut found) => Ok((0..numbers.len()).map(|k| found[format!("p{k}")].take()).collect()),
        Err(e) if numbers.len() > 1 && e.to_string() == "source_temporary" => {
            let mut found = Vec::new();
            for &number in numbers {
                let mut pr = client
                    .graphql(WorkGithubRead::Pull { number }, json!({"o":owner,"r":name,"n":number}))
                    .await?;
                found.push(pr["pullRequest"].take());
            }
            Ok(found)
        }
        Err(e) => Err(e),
    }
}

fn needs_details(node: &Value, author: &str, tracked: bool) -> bool {
    tracked
        || (node["isDraft"] != true
            && (author.is_empty()
                || node["author"]["login"]
                    .as_str()
                    .is_some_and(|login| login.eq_ignore_ascii_case(author))))
}

async fn github(client: &GithubClient<'_>, r: &Saved, repository: &str) -> Result<Snapshot> {
    let s = client.state;
    let (owner, name) = repository.split_once('/').context("invalid_rule")?;
    // Include previously observed open tickets even after their PR disappears
    // from the open inventory (merged, closed, converted to draft).
    let tracked = {
        let conn = s.store.conn();
        let prefix = format!("https://github.com/{repository}/pull/");
        let mut q = conn.prepare(
            "SELECT DISTINCT l.url FROM native_work_links l JOIN work_tickets t
            ON t.id=l.ticket_id AND t.hat_id=l.hat_id AND t.owner_id=l.owner_id
            WHERE l.owner_id=?1 AND l.hat_id=?2 AND t.project=?3 AND t.status NOT IN ('done','cancelled')
              AND substr(l.url,1,length(?4))=?4
              AND (?5 OR EXISTS(SELECT 1 FROM native_work_observations o WHERE o.owner_id=l.owner_id
                  AND o.hat_id=l.hat_id AND o.url=l.url AND o.rule=?6))",
        )?;
        q.query_map(
            params![s.store.owner_id(), r.hat, r.rule.project, prefix, r.rule.enabled, r.id],
            |row| row.get::<_, String>(0),
        )?
        .collect::<rusqlite::Result<BTreeSet<_>>>()?
    };
    let mut items = Vec::new();
    let mut seen = BTreeSet::new();
    let mut cursor = Value::Null;
    // The closed inventory recovers PRs that became ready and closed while
    // the collector was down. Overlap the last check to tolerate concurrent
    // updates during pagination; stable source identities deduplicate replays.
    let cutoff = r
        .repository_coverage
        .get(repository)
        .and_then(|c| c.through)
        .or(r.coverage_through)
        .unwrap_or(r.starts)
        .saturating_sub(300)
        .max(r.starts);
    let mut gap = None;
    for closed in [false, true] {
        let mut cursors = BTreeSet::new();
        loop {
            let repo = client
                .graphql(
                    if closed {
                        WorkGithubRead::Closed { inventory: true }
                    } else {
                        WorkGithubRead::Open { inventory: true }
                    },
                    json!({"o":owner,"r":name,"after":cursor}),
                )
                .await?;
            let prs = &repo["pullRequests"];
            let nodes = prs["nodes"].as_array().context("source_unavailable")?;
            let mut older = false;
            let mut candidates = Vec::new();
            for v in nodes {
                if closed {
                    if iso(&v["updatedAt"]) < cutoff {
                        older = true;
                        break;
                    }
                    if iso(&v["closedAt"]) < cutoff {
                        continue;
                    }
                }
                let n = v["number"].as_u64().context("source_unavailable")?;
                let url = format!("https://github.com/{repository}/pull/{n}");
                if !needs_details(v, &r.rule.author, tracked.contains(&url)) {
                    continue;
                }
                if seen.insert(url) {
                    // Older hosts return full nodes even for an inventory request.
                    if v.get("reviewThreads").is_some() {
                        items.push(with_threads(client, repository, v).await?);
                    } else {
                        candidates.push(n);
                    }
                }
            }
            for numbers in candidates.chunks(5) {
                let nodes = detail_nodes(client, owner, name, numbers).await?;
                for (n, node) in numbers.iter().zip(&nodes) {
                    ensure!(node["number"].as_u64() == Some(*n), "source_unavailable");
                    if needs_details(
                        node,
                        &r.rule.author,
                        tracked.contains(&format!("https://github.com/{repository}/pull/{n}")),
                    ) {
                        items.push(with_threads(client, repository, node).await?);
                    }
                }
            }
            if older || !prs["pageInfo"]["hasNextPage"].as_bool().context("source_unavailable")? {
                break;
            }
            let next = prs["pageInfo"]["endCursor"].as_str().context("source_unavailable")?;
            ensure!(cursors.insert(next.to_owned()), "source_unavailable");
            cursor = json!(next);
        }
        cursor = Value::Null;
    }
    let missing = tracked.difference(&seen).collect::<Vec<_>>();
    for batch in missing.chunks(5) {
        let numbers = batch
            .iter()
            .map(|u| Ok(object_url(&https(u)?).context("invalid_url")?.1))
            .collect::<Result<Vec<_>>>()?;
        let nodes = detail_nodes(client, owner, name, &numbers).await?;
        for v in &nodes {
            if v.is_null() {
                gap = Some("A tracked PR is no longer visible.".into())
            } else {
                items.push(with_threads(client, repository, v).await?);
            }
        }
    }
    Ok(Snapshot {
        items,
        gap,
        repositories: super::Coverage::new(),
    })
}
pub(super) async fn scan(rt: &Runtime, r: &Saved, token: Option<&[u8]>, s: &AppState) -> Result<Snapshot> {
    match r.rule.provider.as_str() {
        "github" => {
            use futures::{StreamExt, stream};
            let client = GithubClient {
                rt,
                state: s,
                rule: Some(r),
                token,
            };
            let repo_timeout = std::time::Duration::from_secs(220 / r.rule.repositories.len().div_ceil(4) as u64);
            let mut items = Vec::new();
            let mut repositories = super::Coverage::new();
            let mut gaps = BTreeMap::<String, Vec<&str>>::new();
            for batch in r.rule.repositories.chunks(4) {
                let mut scans = stream::FuturesOrdered::new();
                for repository in batch {
                    scans.push_back(tokio::time::timeout(repo_timeout, github(&client, r, repository)));
                }
                for repo in batch {
                    let result = scans.next().await.expect("one scan for each repository");
                    let gap = match result {
                        Ok(Ok(snapshot)) => {
                            items.extend(snapshot.items);
                            snapshot.gap
                        }
                        Ok(Err(err)) => Some(failure(&err).into()),
                        Err(_) => Some("Observation timed out.".into()),
                    };
                    repositories.insert(
                        repo.clone(),
                        super::RepositoryCoverage {
                            issue: gap.clone(),
                            through: if gap.is_none() {
                                Some(super::unix_now())
                            } else {
                                r.repository_coverage
                                    .get(repo)
                                    .and_then(|c| c.through)
                                    .or(r.coverage_through)
                            },
                        },
                    );
                    if let Some(reason) = gap {
                        gaps.entry(reason).or_default().push(repo);
                    }
                }
            }
            Ok(Snapshot {
                items,
                repositories,
                gap: (!gaps.is_empty()).then(|| {
                    gaps.into_iter()
                        .map(|(reason, repos)| format!("{}: {reason}", repos.join(", ")))
                        .collect::<Vec<_>>()
                        .join(" ")
                }),
            })
        }
        "feed" => feed(rt, &r.rule.source, token).await,
        _ => anyhow::bail!("invalid_rule"),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detail_reads_follow_matching_authors_and_preserve_tracked_drafts() {
        let mut node = json!({"author":{"login":"Alice"},"isDraft":false});
        assert!(needs_details(&node, "alice", false));
        assert!(needs_details(&node, "", false));
        assert!(!needs_details(&node, "bob", false));
        node["isDraft"] = true.into();
        assert!(!needs_details(&node, "Alice", false));
        assert!(needs_details(&node, "bob", true));
    }
    #[test]
    fn imports_only_explicit_completion_conditions() {
        assert_eq!(
            body_criteria("- unrelated\n## Acceptance criteria\n- [ ] deliver file\n## Background\n- example"),
            ["deliver file"]
        );
    }
    #[test]
    fn canonical_github_identity_ignores_tracking_but_rejects_other_hosts() {
        assert_eq!(
            object_url(&Url::parse("https://github.com/Team/Repo/pull/42?test=1").unwrap()),
            Some(("team/repo".into(), 42, "pull".into()))
        );
        assert!(object_url(&Url::parse("https://example.com/Team/Repo/pull/42").unwrap()).is_none());
        assert!(!repo("../projects"));
    }

    #[test]
    fn reviews_on_older_threads_change_the_revision_even_with_the_same_head_and_checks() {
        let mut pr = json!({
            "number": 7, "title": "Deliver handbook", "state":"OPEN", "headRefOid":"head",
            "createdAt":"2026-01-01T10:00:00Z", "timelineItems":{"nodes":[{"createdAt":"2026-01-02T10:00:00Z"}]},
            "labels":{"nodes":[{"name":"claude-pr-steward-watching"}],"pageInfo":{"hasNextPage":false}},
            "reviewThreads":{"nodes":[{"id":"a","isResolved":false},{"id":"b","isResolved":false}]}
        });
        let first = parse_node("team/project", &pr).unwrap();
        assert_eq!(first.external_owner.as_deref(), Some("PR Steward"));
        assert!(first.observation.contains("Unresolved review threads: 2"));
        assert_eq!(first.created_at, iso(&pr["timelineItems"]["nodes"][0]["createdAt"]));
        pr["reviewThreads"]["nodes"][0]["isResolved"] = true.into();
        let changed = parse_node("team/project", &pr).unwrap();
        assert_ne!(changed.revision, first.revision);
        assert!(changed.observation.contains("Unresolved review threads: 1"));
        assert!(changed.observation.contains("Checks: unconfirmed"));
        pr["labels"]["pageInfo"]["hasNextPage"] = true.into();
        assert!(parse_node("team/project", &pr).is_err());
    }

    #[test]
    fn partial_feed_preserves_unambiguous_valid_objects_only() {
        let item = json!({"url":"https://example.org/a","created_at":1,"title":"Prepare document","revision":"1"});
        let mut duplicate = item.clone();
        duplicate["url"] = "https://example.org/a#fragment".into();
        let mut other = item.clone();
        other["url"] = "https://example.org/b".into();
        let snapshot = parse_feed(Feed {
            complete: true,
            items: vec![item, duplicate, other, Value::Null],
        })
        .unwrap();
        assert_eq!(snapshot.items.len(), 1);
        assert!(snapshot.items[0].url.ends_with("/b"));
        assert!(snapshot.gap.is_some());
    }
}
