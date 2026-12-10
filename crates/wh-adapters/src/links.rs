//! Outside trackers a task can point at. Each provider is a few functions
//! behind one shape, so adding one does not touch the task model: recognise
//! a URL, take a snapshot, read the full detail, post a comment.
//!
//! GitHub goes through the `gh` command and its existing login. The others
//! use a token kept in this machine's keystore.

use crate::keystore::Keystore;
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::time::Duration;
use wh_core::api::TaskLink;

pub const PROVIDERS: [&str; 5] = ["github", "linear", "jira", "gitlab", "sentry"];

/// Recognise a ticket URL. Anything else is a plain link.
pub fn parse(url: &str) -> TaskLink {
    let url = url.trim().to_string();
    let rest = url.split_once("://").map(|x| x.1).unwrap_or(&url);
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    let mut parts = rest.split('/').filter(|p| !p.is_empty());
    let host = parts.next().unwrap_or("").to_lowercase();
    let p: Vec<&str> = parts.collect();
    let (provider, reference) = if host == "github.com" && p.len() >= 4 && matches!(p[2], "issues" | "pull") {
        ("github", format!("{}/{}#{}", p[0], p[1], p[3]))
    } else if host == "linear.app" && p.len() >= 3 && p[1] == "issue" {
        ("linear", p[2].to_string())
    } else if host.ends_with(".atlassian.net") && p.len() >= 2 && p[0] == "browse" {
        ("jira", p[1].to_string())
    } else if host.contains("gitlab") && p.contains(&"issues") && p.contains(&"-") {
        let dash = p.iter().position(|x| *x == "-").unwrap_or(0);
        ("gitlab", format!("{}#{}", p[..dash].join("/"), p.last().unwrap_or(&"")))
    } else if host.ends_with("sentry.io") && p.contains(&"issues") {
        let at = p.iter().position(|x| *x == "issues").unwrap_or(0);
        ("sentry", p.get(at + 1).unwrap_or(&"").to_string())
    } else {
        ("url", String::new())
    };
    TaskLink { provider: provider.into(), reference, url, ..Default::default() }
}

fn host_of(url: &str) -> &str {
    url.split_once("://").map(|x| x.1).unwrap_or(url).split('/').next().unwrap_or("")
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

fn clip(text: &str, max: usize) -> String {
    let one: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= max {
        one
    } else {
        format!("{}…", one.chars().take(max).collect::<String>())
    }
}

/// What an outside item says right now: a snapshot for the task, a short
/// summary for its description, and the full text for an agent that asks.
pub struct Fetched {
    pub link: TaskLink,
    pub summary: String,
    pub detail: String,
}

pub struct Links<'a> {
    pub keystore: &'a dyn Keystore,
    pub http: reqwest::Client,
}

impl Links<'_> {
    fn token(&self, provider: &str) -> Result<String> {
        self.keystore
            .get(&format!("provider-{provider}"))?
            .ok_or_else(|| anyhow!("this machine has no {provider} credential; add one with `wheelhouse provider set {provider}`"))
    }

    /// Providers this machine can read.
    pub async fn available(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(gh) = crate::find_program("gh") {
            if crate::run(&gh.to_string_lossy(), &["auth", "status"], Duration::from_secs(8)).await.is_ok() {
                out.push("github".to_string());
            }
        }
        for p in &PROVIDERS[1..] {
            if matches!(self.keystore.get(&format!("provider-{p}")), Ok(Some(_))) {
                out.push(p.to_string());
            }
        }
        out
    }

    async fn get_json(&self, req: reqwest::RequestBuilder) -> Result<Value> {
        let resp = req.timeout(Duration::from_secs(15)).send().await?;
        let status = resp.status();
        if !status.is_success() {
            bail!("the provider answered {}", status.as_u16());
        }
        Ok(resp.json().await?)
    }

    pub async fn fetch(&self, link: &TaskLink) -> Result<Fetched> {
        let mut out = link.clone();
        out.fetched_ms = wh_core::now_ms();
        let (body, comments): (String, Vec<(String, String)>) = match link.provider.as_str() {
            "github" => {
                let gh = crate::find_program("gh").ok_or_else(|| anyhow!("the gh command is not installed"))?;
                let kind = if link.url.contains("/pull/") { "pr" } else { "issue" };
                let raw = crate::run(&gh.to_string_lossy(), &[kind, "view", &link.url, "--json", "title,state,assignees,updatedAt,body,comments"], Duration::from_secs(20)).await?;
                let v: Value = serde_json::from_str(&raw)?;
                out.title = s(&v["title"]);
                out.status = s(&v["state"]).to_lowercase();
                out.assignee = v["assignees"].as_array().map(|a| a.iter().map(|x| s(&x["login"])).collect::<Vec<_>>().join(", ")).unwrap_or_default();
                out.updated = s(&v["updatedAt"]);
                let comments = v["comments"].as_array().map(|a| a.iter().map(|c| (s(&c["author"]["login"]), s(&c["body"]))).collect()).unwrap_or_default();
                (s(&v["body"]), comments)
            }
            "linear" => {
                let q = "query($id:String!){issue(id:$id){title updatedAt description state{name} assignee{name} comments{nodes{body user{name}}}}}";
                let v = self
                    .get_json(self.http.post("https://api.linear.app/graphql").header("authorization", self.token("linear")?).json(&json!({"query": q, "variables": {"id": link.reference}})))
                    .await?;
                let i = &v["data"]["issue"];
                if i.is_null() {
                    bail!("Linear has no issue {}", link.reference);
                }
                out.title = s(&i["title"]);
                out.status = s(&i["state"]["name"]).to_lowercase();
                out.assignee = s(&i["assignee"]["name"]);
                out.updated = s(&i["updatedAt"]);
                let comments = i["comments"]["nodes"].as_array().map(|a| a.iter().map(|c| (s(&c["user"]["name"]), s(&c["body"]))).collect()).unwrap_or_default();
                (s(&i["description"]), comments)
            }
            "jira" => {
                // The credential is "email:token".
                let cred = self.token("jira")?;
                let (email, token) = cred.split_once(':').context("the jira credential must be email:token")?;
                let url = format!("https://{}/rest/api/2/issue/{}?fields=summary,status,assignee,updated,description,comment", host_of(&link.url), link.reference);
                let v = self.get_json(self.http.get(url).basic_auth(email, Some(token))).await?;
                let f = &v["fields"];
                out.title = s(&f["summary"]);
                out.status = s(&f["status"]["name"]).to_lowercase();
                out.assignee = s(&f["assignee"]["displayName"]);
                out.updated = s(&f["updated"]);
                let comments = f["comment"]["comments"].as_array().map(|a| a.iter().map(|c| (s(&c["author"]["displayName"]), s(&c["body"]))).collect()).unwrap_or_default();
                (s(&f["description"]), comments)
            }
            "gitlab" => {
                let (project, iid) = link.reference.split_once('#').context("bad gitlab reference")?;
                let base = format!("https://{}/api/v4/projects/{}/issues/{iid}", host_of(&link.url), project.replace('/', "%2F"));
                let token = self.token("gitlab")?;
                let v = self.get_json(self.http.get(&base).header("private-token", &token)).await?;
                out.title = s(&v["title"]);
                out.status = s(&v["state"]);
                out.assignee = s(&v["assignee"]["username"]);
                out.updated = s(&v["updated_at"]);
                let notes = self.get_json(self.http.get(format!("{base}/notes?sort=asc")).header("private-token", &token)).await.unwrap_or(Value::Null);
                let comments = notes.as_array().map(|a| a.iter().filter(|n| n["system"] != true).map(|n| (s(&n["author"]["username"]), s(&n["body"]))).collect()).unwrap_or_default();
                (s(&v["description"]), comments)
            }
            "sentry" => {
                let v = self.get_json(self.http.get(format!("https://sentry.io/api/0/issues/{}/", link.reference)).bearer_auth(self.token("sentry")?)).await?;
                out.title = s(&v["title"]);
                out.status = s(&v["status"]);
                out.assignee = s(&v["assignedTo"]["name"]);
                out.updated = s(&v["lastSeen"]);
                (format!("{}\nculprit: {}\nevents: {}, users: {}\nfirst seen {}, last seen {}", s(&v["metadata"]["value"]), s(&v["culprit"]), s(&v["count"]), v["userCount"], s(&v["firstSeen"]), s(&v["lastSeen"])), vec![])
            }
            _ => bail!("{} is a plain link with nothing to fetch", link.url),
        };
        let mut detail = format!("{}\n{} · {} · {}\n\n{}", out.title, out.status, if out.assignee.is_empty() { "unassigned" } else { &out.assignee }, link.url, body.trim());
        for (who, text) in &comments {
            detail.push_str(&format!("\n\n--- {who}:\n{}", text.trim()));
        }
        Ok(Fetched { summary: clip(&body, 400), detail, link: out })
    }

    /// Post a comment on the outside item. Only called when write-back is on.
    pub async fn comment(&self, link: &TaskLink, body: &str) -> Result<()> {
        match link.provider.as_str() {
            "github" => {
                let gh = crate::find_program("gh").ok_or_else(|| anyhow!("the gh command is not installed"))?;
                let kind = if link.url.contains("/pull/") { "pr" } else { "issue" };
                crate::run(&gh.to_string_lossy(), &[kind, "comment", &link.url, "--body", body], Duration::from_secs(20)).await?;
                Ok(())
            }
            other => bail!("write-back to {other} is not built yet"),
        }
    }
}

/// Whether an outside status means the item is finished.
pub fn is_closed(status: &str) -> bool {
    matches!(status.to_lowercase().as_str(), "closed" | "merged" | "done" | "resolved" | "canceled" | "cancelled" | "completed")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_ticket_urls() {
        let p = |u: &str| {
            let l = parse(u);
            (l.provider, l.reference)
        };
        assert_eq!(p("https://github.com/acme/app/issues/12"), ("github".into(), "acme/app#12".into()));
        assert_eq!(p("https://github.com/acme/app/pull/7#issuecomment-1"), ("github".into(), "acme/app#7".into()));
        assert_eq!(p("https://linear.app/acme/issue/ENG-431/fix-the-thing"), ("linear".into(), "ENG-431".into()));
        assert_eq!(p("https://acme.atlassian.net/browse/OPS-9?focused=1"), ("jira".into(), "OPS-9".into()));
        assert_eq!(p("https://gitlab.com/group/sub/proj/-/issues/44"), ("gitlab".into(), "group/sub/proj#44".into()));
        assert_eq!(p("https://acme.sentry.io/issues/4509/?project=1"), ("sentry".into(), "4509".into()));
        assert_eq!(p("https://example.com/notes"), ("url".into(), String::new()));
    }
}
