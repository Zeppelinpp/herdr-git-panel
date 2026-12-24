//! Read-only pull/merge requests for an explicitly selected Git remote.
pub mod diff;

use crate::git::{command, Remote, Repo};
use anyhow::{anyhow, bail, ensure, Context, Result};
use serde_json::Value;
use std::collections::HashMap;
use url::{form_urlencoded::byte_serialize, Url};

#[derive(Clone, Debug)]
pub struct Request {
    pub number: u64,
    pub reference: String,
    pub title: String,
    pub state: State,
    pub author: String,
    pub source: String,
    pub target: String,
    pub url: String,
    pub description: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Open,
    Merged,
    Closed,
}

/// Most recently updated first. Branch queries exclude same-named branches in forks.
pub fn list(
    repo: &Repo,
    remote: &str,
    hosts: &HashMap<String, String>,
    source: Option<&str>,
    target: Option<&str>,
) -> Result<Vec<Request>> {
    for branch in [source, target].into_iter().flatten() {
        ensure!(
            !branch.is_empty() && !branch.starts_with('-') && !branch.chars().any(char::is_control),
            "Invalid branch name"
        );
        repo.git(&["check-ref-format", &format!("refs/heads/{branch}")])
            .map_err(|_| anyhow!("Invalid branch name"))?;
    }
    let forge = Forge::resolve(repo, remote, hosts)?;
    let data = forge.query(repo, &forge.list_endpoint(source, target))?;
    forge.requests(&data, source, target)
}

pub fn get(
    repo: &Repo,
    remote: &str,
    hosts: &HashMap<String, String>,
    number: u64,
) -> Result<Request> {
    ensure!(number > 0, "Request number must be positive");
    let forge = Forge::resolve(repo, remote, hosts)?;
    let data = forge.query(repo, &format!("{}/{number}", forge.endpoint()))?;
    let request = forge.request(&data)?;
    ensure!(
        request.number == number,
        "Forge returned a different request"
    );
    Ok(request)
}

#[derive(Debug)]
pub struct RequestCommit {
    pub sha: String,
    pub message: String,
}

#[derive(Debug)]
pub struct RequestCommits {
    pub entries: Vec<RequestCommit>,
    pub limited: bool,
}

pub fn commits(
    repo: &Repo,
    remote: &str,
    hosts: &HashMap<String, String>,
    number: u64,
) -> Result<RequestCommits> {
    // GitHub's pull request commits endpoint caps its output at 250 commits.
    const MAX_COMMITS: usize = 250;
    const MAX_MESSAGE_BYTES: usize = 1024 * 1024;
    const PER_PAGE: usize = 100;

    ensure!(number > 0, "Request number must be positive");
    let forge = Forge::resolve(repo, remote, hosts)?;
    let endpoint = forge.endpoint();
    let mut preview = RequestCommits {
        entries: Vec::new(),
        limited: false,
    };
    let mut bytes = 0;
    for page in 1..=MAX_COMMITS.div_ceil(PER_PAGE) {
        let data = forge.query(
            repo,
            &format!("{endpoint}/{number}/commits?per_page={PER_PAGE}&page={page}"),
        )?;
        let rows = data.as_array().context("Expected a list of commits")?;
        for row in rows {
            let (id, message) = match forge.provider {
                Provider::GitHub => (&row["sha"], &row["commit"]["message"]),
                Provider::GitLab => (&row["id"], &row["message"]),
            };
            let sha = id
                .as_str()
                .filter(|id| {
                    matches!(id.len(), 40 | 64) && id.bytes().all(|c| c.is_ascii_hexdigit())
                })
                .context("Invalid commit ID")?;
            let message = message.as_str().context("Missing commit message")?;
            bytes += message.len();
            if bytes > MAX_MESSAGE_BYTES {
                preview.limited = true;
                return Ok(preview);
            }
            preview.entries.push(RequestCommit {
                sha: sha.into(),
                message: markdown_source(message),
            });
            if preview.entries.len() == MAX_COMMITS {
                preview.limited = true;
                return Ok(preview);
            }
        }
        if rows.len() < PER_PAGE {
            break;
        }
    }
    Ok(preview)
}

const LIMIT: usize = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Provider {
    GitHub,
    GitLab,
}

// Keep the status for capability detection without exposing CLI diagnostics,
// which can contain credentials, response bodies or terminal escapes.
#[derive(Debug)]
struct HttpError {
    program: &'static str,
    host: String,
    status: u16,
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} query to {} failed: HTTP {}",
            self.program, self.host, self.status
        )?;
        match self.status {
            401 => f.write_str(" (authentication required)"),
            403 => f.write_str(" (access denied)"),
            404 => f.write_str(" (resource or endpoint not found)"),
            _ => Ok(()),
        }
    }
}

impl std::error::Error for HttpError {}

fn http_status(diagnostic: &str) -> Option<u16> {
    // glab: HTTP 404; gh: Not Found (HTTP 404).
    diagnostic.lines().find_map(|line| {
        let (_, tail) = line.split_once("HTTP ")?;
        let status = tail
            .split(|c: char| !c.is_ascii_digit())
            .next()?
            .parse()
            .ok()?;
        (400..=599).contains(&status).then_some(status)
    })
}

struct Forge {
    remote: Remote,
    provider: Provider,
}

impl Forge {
    fn resolve(repo: &Repo, name: &str, hosts: &HashMap<String, String>) -> Result<Self> {
        ensure!(
            !name.starts_with('-') && !name.chars().any(char::is_control),
            "Invalid remote"
        );
        let remote = repo
            .remote(name)
            .map_err(|_| anyhow!("Select a configured HTTP or SSH remote"))?;
        Self::new(remote, hosts)
    }

    fn new(mut remote: Remote, hosts: &HashMap<String, String>) -> Result<Self> {
        // CLI environment credentials may apply to more than one host. Never
        // infer a credential destination from a substring of a remote hostname.
        remote.host.make_ascii_lowercase();
        ensure!(
            remote.host.split('.').all(|part| {
                !part.is_empty()
                    && !part.starts_with('-')
                    && !part.ends_with('-')
                    && part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            }),
            "Invalid forge hostname"
        );
        let provider = match (
            hosts.get(&remote.host).map(String::as_str),
            remote.host.as_str(),
        ) {
            (Some("github"), _) | (None, "github.com") => Provider::GitHub,
            (Some("gitlab"), _) | (None, "gitlab.com") => Provider::GitLab,
            _ => bail!(
                "Unknown forge {}; map this hostname to github or gitlab in config.json hosts",
                remote.host
            ),
        };
        ensure!(
            valid_project(&remote.project, provider),
            "Invalid forge project path"
        );
        Ok(Self { remote, provider })
    }

    fn endpoint(&self) -> String {
        let project = &self.remote.project;
        match self.provider {
            Provider::GitHub => format!("repos/{project}/pulls"),
            Provider::GitLab => format!("projects/{}/merge_requests", encode(project)),
        }
    }

    fn list_endpoint(&self, branch: Option<&str>, target: Option<&str>) -> String {
        let mut path = format!("{}?state=all&per_page={LIMIT}", self.endpoint());
        match self.provider {
            Provider::GitHub => {
                path.push_str("&sort=updated&direction=desc");
                if let Some(branch) = branch {
                    let owner = self.remote.project.split('/').next().unwrap();
                    path.push_str(&format!("&head={owner}%3A{}", encode(branch)));
                }
            }
            Provider::GitLab => {
                path.push_str("&scope=all&order_by=updated_at&sort=desc");
                if let Some(branch) = branch {
                    path.push_str(&format!("&source_branch={}", encode(branch)));
                }
            }
        }
        if let Some(target) = target {
            let parameter = match self.provider {
                Provider::GitHub => "base",
                Provider::GitLab => "target_branch",
            };
            path.push_str(&format!("&{parameter}={}", encode(target)));
        }
        path
    }

    fn query(&self, repo: &Repo, endpoint: &str) -> Result<Value> {
        let program = match self.provider {
            Provider::GitHub => "gh",
            Provider::GitLab => "glab",
        };
        let args = [
            "api",
            "--hostname",
            &self.remote.host,
            "--method",
            "GET",
            endpoint,
        ]
        .map(str::to_string);
        let output = command(program, &args, &repo.path, 30).map_err(|error| {
            let diagnostic = error.to_string();
            if let Some(status) = http_status(&diagnostic) {
                return anyhow::Error::new(HttpError {
                    program,
                    host: self.remote.host.clone(),
                    status,
                });
            }
            if diagnostic.starts_with("Could not start ") {
                return anyhow!("Could not start {program}; check installation and PATH");
            }
            if diagnostic.starts_with(&format!("{program} timed out")) {
                return anyhow!("{program} query to {} timed out", self.remote.host);
            }
            anyhow!(
                "{program} query failed for {}; check connectivity and CLI authentication",
                self.remote.host
            )
        })?;
        serde_json::from_str(&output).map_err(|_| anyhow!("Invalid JSON from {program}"))
    }

    fn requests(
        &self,
        data: &Value,
        branch: Option<&str>,
        target: Option<&str>,
    ) -> Result<Vec<Request>> {
        let rows = data.as_array().context("Expected a list of requests")?;
        let mut requests = Vec::new();
        for row in rows {
            let request = self.request(row)?;
            if target.is_some_and(|branch| request.target != branch) {
                continue;
            }
            if let Some(branch) = branch {
                // GitLab's source_branch filter also matches forks.
                let local = match self.provider {
                    Provider::GitHub => row["head"]["repo"]["full_name"]
                        .as_str()
                        .is_some_and(|name| name.eq_ignore_ascii_case(&self.remote.project)),
                    Provider::GitLab => row["source_project_id"]
                        .as_u64()
                        .is_some_and(|id| Some(id) == row["target_project_id"].as_u64()),
                };
                if !local || request.source != branch {
                    continue;
                }
            }
            requests.push(request);
            if requests.len() == LIMIT {
                break;
            }
        }
        Ok(requests)
    }

    fn request(&self, row: &Value) -> Result<Request> {
        let state = match (&self.provider, row["state"].as_str()) {
            (Provider::GitHub, Some("open")) => State::Open,
            (Provider::GitHub, Some("closed"))
                if row["merged_at"].is_string() || row["merged"] == true =>
            {
                State::Merged
            }
            // GitLab locks an open request while merging it.
            (Provider::GitLab, Some("opened" | "locked")) => State::Open,
            (Provider::GitLab, Some("merged")) => State::Merged,
            (_, Some("closed")) => State::Closed,
            _ => bail!("Unexpected request state"),
        };
        let title = line(&row["title"])?;
        let (number, prefix) = match self.provider {
            Provider::GitHub => (number(&row["number"])?, '#'),
            Provider::GitLab => (number(&row["iid"])?, '!'),
        };
        let reference = format!("{prefix}{number}");
        let request = match self.provider {
            Provider::GitHub => Request {
                number,
                reference,
                title,
                state,
                author: author(&row["user"], "login")?,
                source: line(&row["head"]["ref"])?,
                target: line(&row["base"]["ref"])?,
                url: row["html_url"]
                    .as_str()
                    .context("Missing request URL")?
                    .into(),
                description: description(&row["body"])?,
            },
            Provider::GitLab => Request {
                number,
                reference,
                title,
                state,
                author: author(&row["author"], "username")?,
                source: line(&row["source_branch"])?,
                target: line(&row["target_branch"])?,
                url: row["web_url"]
                    .as_str()
                    .context("Missing request URL")?
                    .into(),
                description: description(&row["description"])?,
            },
        };
        self.request_url(&request.url, request.number)?;
        Ok(request)
    }

    fn request_path(&self, number: u64) -> String {
        let route = match self.provider {
            Provider::GitHub => "pull",
            Provider::GitLab => "-/merge_requests",
        };
        format!("/{}/{route}/{number}", self.remote.project)
    }

    fn request_url(&self, raw: &str, number: u64) -> Result<Url> {
        let url = Url::parse(raw).context("Invalid request URL")?;
        let path = self.request_path(number);
        ensure!(
            matches!(url.scheme(), "http" | "https")
                && url.host_str() == Some(&self.remote.host)
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
                && url.path().eq_ignore_ascii_case(&path)
                && url.as_str() == raw
                && !raw.chars().any(char::is_control),
            "Unexpected request URL"
        );
        Ok(url)
    }
}

fn valid_project(project: &str, provider: Provider) -> bool {
    let mut parts = project.split('/');
    let depth = parts.clone().count();
    depth >= 2
        && (depth == 2 || provider == Provider::GitLab)
        && parts.all(|part| {
            !matches!(part, "" | "." | "..")
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
        })
}

fn encode(value: &str) -> String {
    byte_serialize(value.as_bytes()).collect()
}

fn number(value: &Value) -> Result<u64> {
    value
        .as_u64()
        .filter(|&n| n > 0)
        .context("Invalid request number")
}

fn author(value: &Value, field: &str) -> Result<String> {
    if value.is_null() {
        Ok("unknown".into())
    } else {
        line(&value[field])
    }
}

fn line(value: &Value) -> Result<String> {
    let text = value
        .as_str()
        .context("Missing request field")?
        .replace(char::is_control, " ");
    ensure!(!text.trim().is_empty(), "Empty request field");
    Ok(text)
}

fn description(value: &Value) -> Result<String> {
    if value.is_null() {
        return Ok(String::new());
    }
    value
        .as_str()
        .map(markdown_source)
        .context("Invalid request description")
}

fn markdown_source(value: &str) -> String {
    value
        .replace("\r\n", "\n")
        .replace(|c: char| !matches!(c, '\n' | '\t') && c.is_control(), " ")
}
