//! Run only the built-in Work observation reads under this host's GitHub CLI identity.
use crate::{projects::Probes, uplink::Uplink};
use anyhow::{Context, Result, ensure};
use hennery_proto::{frames::HostFrame, github::WorkGithubRead};
use serde_json::{Value, json};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
};

impl Probes {
    pub fn work_github(&self, uplink: &Uplink, request_id: String, read: WorkGithubRead, variables: Value) {
        let Ok(slot) = self.github_reads.clone().try_acquire_owned() else {
            uplink.reply(failed(request_id, "busy"));
            return;
        };
        let uplink = uplink.clone();
        tokio::spawn(async move {
            let response =
                tokio::time::timeout(Duration::from_secs(25), execute(Command::new("gh"), read, variables)).await;
            drop(slot);
            uplink.reply(match response {
                Ok(Ok(result)) => HostFrame::WorkGithubResult { request_id, result },
                _ => failed(request_id, "host_github_unavailable"),
            });
        });
    }
}
fn failed(request_id: String, code: &str) -> HostFrame {
    HostFrame::Error {
        request_id,
        code: code.into(),
        message: "Host GitHub read unavailable.".into(),
    }
}
fn name(value: &Value) -> Result<&str> {
    let s = value.as_str().context("missing name")?;
    ensure!(
        !s.is_empty()
            && s.len() <= 100
            && s != "."
            && s != ".."
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')),
        "invalid name"
    );
    Ok(s)
}
fn endpoint(read: &WorkGithubRead, vars: &Value) -> Result<String> {
    use WorkGithubRead::*;
    let owner = name(&vars["o"])?;
    let repo = name(&vars["r"])?;
    let valid_number = |n: u64| (1..=i32::MAX as u64).contains(&n);
    let valid_cursor = |v: &Value| {
        v.as_str()
            .is_some_and(|s| !s.is_empty() && s.len() <= 2048 && !s.chars().any(char::is_control))
    };
    let obj = vars.as_object().context("missing variables")?;
    let count = match read {
        Open | Closed => {
            ensure!(obj.contains_key("after") && (vars["after"].is_null() || valid_cursor(&vars["after"])));
            3
        }
        Threads { number } => {
            ensure!(valid_number(*number) && vars["n"].as_u64() == Some(*number) && valid_cursor(&vars["c"]));
            4
        }
        Pull { number } => {
            ensure!(valid_number(*number) && vars["n"].as_u64() == Some(*number));
            3
        }
        Tracked { numbers } => {
            ensure!(!numbers.is_empty() && numbers.len() <= 25 && numbers.iter().copied().all(valid_number));
            2
        }
        Issue { number } => {
            ensure!(valid_number(*number) && obj.len() == 2);
            return Ok(format!("repos/{owner}/{repo}/issues/{number}"));
        }
    };
    ensure!(obj.len() == count);
    Ok("graphql".into())
}

async fn execute(mut cmd: Command, read: WorkGithubRead, variables: Value) -> Result<Value> {
    let path = endpoint(&read, &variables)?;
    cmd.current_dir("/")
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .args(["api", "--hostname", "github.com", &path]);
    let input = if matches!(read, WorkGithubRead::Issue { .. }) {
        None
    } else {
        cmd.args(["--method", "POST", "--input", "-"]);
        Some(serde_json::to_vec(
            &json!({"query":read.query(),"variables":variables}),
        )?)
    };
    let mut child = cmd
        .kill_on_drop(true)
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    if let Some(input) = input {
        child.stdin.take().context("stdin")?.write_all(&input).await?;
    }
    const LIMIT: u64 = 2 << 20;
    let mut output = Vec::new();
    child
        .stdout
        .take()
        .context("stdout")?
        .take(LIMIT + 1)
        .read_to_end(&mut output)
        .await?;
    ensure!(output.len() as u64 <= LIMIT && child.wait().await?.success());
    Ok(serde_json::from_slice(&output)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[tokio::test]
    async fn gh_receives_fixed_query_on_stdin() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let tmp = tempfile::tempdir().unwrap();
        let executable = tmp.path().join("gh");
        fs::write(
            &executable,
            r#"#!/bin/sh
test "$PWD" = / || exit 1
test "$*" = "api --hostname github.com graphql --method POST --input -" || exit 1
cat
"#,
        )
        .unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
        let vars = json!({"o":"owner","r":"repository","after":null});
        let response = execute(Command::new(executable), WorkGithubRead::Open, vars.clone())
            .await
            .unwrap();
        assert_eq!(response["variables"], vars);
        assert!(response["query"].as_str().unwrap().contains("states:[OPEN]"));
    }

    #[test]
    fn only_fixed_reads_for_valid_objects() {
        let issue = WorkGithubRead::Issue { number: 42 };
        assert_eq!(
            endpoint(&issue, &json!({"o":"owner","r":"repo"})).unwrap(),
            "repos/owner/repo/issues/42"
        );
        for vars in [
            json!({"o":"..","r":"x"}),
            json!({"o":"owner","r":"x?redirect=1"}),
            json!({"o":"x","r":"y","query":"mutation{}"}),
        ] {
            assert!(endpoint(&issue, &vars).is_err());
        }
        assert!(
            endpoint(
                &WorkGithubRead::Tracked { numbers: vec![1; 26] },
                &json!({"o":"x","r":"y"})
            )
            .is_err()
        );
    }
}
