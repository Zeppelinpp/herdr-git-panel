//! Read-only review of the patches supplied by the selected forge.
use super::{valid_project, Forge, HttpError, Provider};
use crate::git::Repo;
use anyhow::{anyhow, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use url::Url;

#[derive(Debug)]
pub struct File {
    pub path: String,
    pub patch: String,
    pub counts: Option<(usize, usize)>,
    pub reference: Reference,
}

/// File coordinates in the forge snapshot, independent of any local checkout.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reference {
    request_url: String,
    provider: Provider,
    old: FileLink,
    new: FileLink,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct FileLink {
    path: String,
    blob_url: Option<String>,
}

impl Reference {
    pub fn new_lines(&self, start: usize, end: usize) -> String {
        self.lines(&self.new, "new side", start, end)
    }

    pub fn old_lines(&self, start: usize, end: usize) -> String {
        self.lines(&self.old, "old side", start, end)
    }

    fn lines(&self, file: &FileLink, side: &str, start: usize, end: usize) -> String {
        if let Some(url) = &file.blob_url {
            let anchor = if start == end {
                format!("L{start}")
            } else if self.provider == Provider::GitLab {
                format!("L{start}-{end}")
            } else {
                format!("L{start}-L{end}")
            };
            return format!("{url}#{anchor}");
        }
        format!(
            "{} · {}:L{start}-L{end} ({side})",
            self.request_url, file.path
        )
    }
}

#[cfg(test)]
pub(crate) fn gitlab_fixture_reference(path: &str) -> Reference {
    let provider = Provider::GitLab;
    let project = "org/project";
    let request = Url::parse("https://gitlab.example.com/org/project/-/merge_requests/45").unwrap();
    ReviewLinks {
        old: blob_root(&request, provider, project, &"a".repeat(40)),
        new: blob_root(&request, provider, project, &"b".repeat(40)),
        provider,
        request,
    }
    .file((path, path.into()), (path, path.into()))
}

struct ReviewLinks {
    request: Url,
    provider: Provider,
    old: Option<Url>,
    new: Option<Url>,
}

impl ReviewLinks {
    fn resolve(forge: &Forge, repo: &Repo, detail: &Value, number: u64) -> Result<Self> {
        let project = &forge.remote.project;
        let provider = forge.provider;
        let url_key = match provider {
            Provider::GitHub => "html_url",
            Provider::GitLab => "web_url",
        };
        let request = match detail[url_key]
            .as_str()
            .and_then(|raw| forge.request_url(raw, number).ok())
        {
            Some(url) => url,
            None => Url::parse(&format!(
                "https://{}{}",
                forge.remote.host,
                forge.request_path(number)
            ))?,
        };
        let (head_project, head, base) = match provider {
            Provider::GitLab => {
                let head = oid(&detail["diff_refs"]["head_sha"]);
                let source = head.and_then(|_| gitlab_source_project(forge, repo, detail));
                (
                    source,
                    head,
                    oid(&detail["diff_refs"]["base_sha"]).map(str::to_owned),
                )
            }
            Provider::GitHub => {
                let head = oid(&detail["head"]["sha"]);
                let head_project = detail["head"]["repo"]["full_name"]
                    .as_str()
                    .filter(|name| valid_project(name, provider))
                    .unwrap_or(project)
                    .to_owned();
                // PR patches use a three-dot comparison. The base branch tip can
                // have different old-side line numbers from the actual merge base.
                let base = oid(&detail["base"]["sha"])
                    .zip(head)
                    .and_then(|(base, head)| {
                        let endpoint =
                            format!("repos/{project}/compare/{base}...{head}?per_page=1&page=2");
                        let result = forge.query(repo, &endpoint).ok()?;
                        // When the base tip already contains head but the PR
                        // still exposes a historical patch, this is not its base.
                        oid(&result["merge_base_commit"]["sha"])
                            .filter(|sha| !sha.eq_ignore_ascii_case(head))
                            .map(str::to_owned)
                    });
                (Some(head_project), head, base)
            }
        };
        Ok(Self {
            old: base
                .as_deref()
                .and_then(|sha| blob_root(&request, provider, project, sha)),
            new: head
                .zip(head_project.as_deref())
                .and_then(|(sha, project)| blob_root(&request, provider, project, sha)),
            provider,
            request,
        })
    }

    fn file(&self, old: (&str, String), new: (&str, String)) -> Reference {
        let link = |root: Option<&Url>, (raw, path)| FileLink {
            path,
            blob_url: file_url(root, raw),
        };
        Reference {
            request_url: self.request.to_string(),
            provider: self.provider,
            old: link(self.old.as_ref(), old),
            new: link(self.new.as_ref(), new),
        }
    }
}

fn gitlab_source_project(forge: &Forge, repo: &Repo, detail: &Value) -> Option<String> {
    let Some(source) = detail["source_project_id"].as_u64() else {
        return Some(forge.remote.project.clone());
    };
    if detail["target_project_id"] == source {
        return Some(forge.remote.project.clone());
    }
    // MR details identify a fork by ID; resolve the path on the same forge.
    let project = forge.query(repo, &format!("projects/{source}")).ok()?;
    if project["id"] != source {
        return None;
    }
    project["path_with_namespace"]
        .as_str()
        .filter(|name| valid_project(name, Provider::GitLab))
        .map(str::to_owned)
}

fn oid(value: &Value) -> Option<&str> {
    value.as_str().filter(|sha| {
        matches!(sha.len(), 40 | 64)
            && sha.bytes().all(|c| c.is_ascii_hexdigit())
            && sha.bytes().any(|c| c != b'0')
    })
}

fn blob_root(request: &Url, provider: Provider, project: &str, sha: &str) -> Option<Url> {
    let mut url = request.clone();
    {
        let mut path = url.path_segments_mut().ok()?;
        path.clear().extend(project.split('/'));
        if provider == Provider::GitLab {
            path.push("-");
        }
        path.push("blob").push(sha);
    }
    Some(url)
}

fn file_url(root: Option<&Url>, raw: &str) -> Option<String> {
    if raw.split('/').any(|name| matches!(name, "" | "." | "..")) {
        return None;
    }
    let mut url = root?.clone();
    url.path_segments_mut().ok()?.extend(raw.split('/'));
    Some(url.into())
}

const PER_PAGE: usize = 100;
const MAX_FILES: usize = 3000;
const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_LINES: usize = 100_000;

pub fn files(
    repo: &Repo,
    remote: &str,
    hosts: &HashMap<String, String>,
    number: u64,
) -> Result<Vec<File>> {
    ensure!(number > 0, "Request number must be positive");
    let forge = Forge::resolve(repo, remote, hosts)?;
    let request = format!("{}/{number}", forge.endpoint());
    // A short page alone cannot prove completeness: GitHub caps /files at
    // 3000 files, and GitLab can limit /diffs and report "1000+" changes.
    let detail = forge.query(repo, &request)?;
    let (id, endpoint, count) = match forge.provider {
        Provider::GitHub => ("number", "files", detail["changed_files"].as_u64()),
        Provider::GitLab => (
            "iid",
            "diffs",
            detail["changes_count"]
                .as_str()
                .and_then(|s| s.parse().ok()),
        ),
    };
    ensure!(detail[id] == number, "Forge returned a different request");
    let count = count.context("File count unavailable or capped; cannot load a complete diff")?;
    ensure!(count > 0, "No changed files available for this request");
    ensure!(count <= MAX_FILES as u64, "Diff exceeds {MAX_FILES} files");
    let count = count as usize;
    let links = ReviewLinks::resolve(&forge, repo, &detail, number)?;
    let mut files = Vec::with_capacity(count);
    let mut paths = HashSet::new();
    let mut bytes = 0;
    let mut page = 0;
    while files.len() < count {
        page += 1;
        let url = format!("{request}/{endpoint}?per_page={PER_PAGE}&page={page}");
        let (data, expected) = match forge.query(repo, &url) {
            Ok(data) => (data, PER_PAGE.min(count - files.len())),
            // Older GitLab releases (including 13.12) only support /changes.
            // Never mix legacy and paged results or retry an authorization failure.
            Err(error)
                if matches!(forge.provider, Provider::GitLab)
                    && page == 1
                    && error
                        .downcast_ref::<HttpError>()
                        .is_some_and(|e| e.status == 404) =>
            {
                let mut legacy = forge.query(repo, &format!("{request}/changes"))?;
                ensure!(
                    legacy["iid"] == number,
                    "Forge returned a different request"
                );
                ensure!(legacy["overflow"] != true, "GitLab truncated this MR diff");
                (legacy["changes"].take(), count)
            }
            Err(error) => return Err(error),
        };
        let rows = data
            .as_array()
            .context("Expected a list of changed files")?;
        ensure!(
            rows.len() == expected,
            "Incomplete or changed file list; refresh the request"
        );
        for row in rows {
            let change = Change::deserialize(row).map_err(|_| anyhow!("Invalid changed file"))?;
            let file = change.file(&links)?;
            bytes += file.path.len() + file.patch.len();
            ensure!(bytes <= MAX_BYTES, "Diff exceeds 8 MiB");
            ensure!(
                paths.insert(file.path.clone()),
                "Duplicate file in request diff; refresh the request"
            );
            files.push(file);
        }
    }
    // A link is only valid for the patch revision that supplied the line
    // numbers. Recheck even a single page when generating commit permalinks.
    if page > 1 || links.old.is_some() || links.new.is_some() {
        let latest = forge.query(repo, &request)?;
        let unchanged = match forge.provider {
            Provider::GitHub => ["head", "base"].iter().all(|&side| {
                detail[side]["sha"].is_string() && detail[side]["sha"] == latest[side]["sha"]
            }),
            Provider::GitLab => {
                detail["diff_refs"].is_object() && detail["diff_refs"] == latest["diff_refs"]
            }
        };
        ensure!(
            latest[id] == number && unchanged,
            "Request changed while loading files; refresh the request"
        );
    }
    Ok(files)
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Status {
    Added,
    Removed,
    Renamed,
    Copied,
    #[serde(alias = "changed", alias = "unchanged")]
    Modified,
}

#[derive(Deserialize)]
struct Change<'a> {
    #[serde(alias = "filename")]
    new_path: &'a str,
    #[serde(alias = "previous_filename")]
    old_path: Option<&'a str>,
    #[serde(alias = "patch")]
    diff: Option<&'a str>,
    status: Option<Status>,
    additions: Option<usize>,
    deletions: Option<usize>,
    a_mode: Option<&'a str>,
    b_mode: Option<&'a str>,
    #[serde(default)]
    new_file: bool,
    #[serde(default)]
    deleted_file: bool,
    #[serde(default)]
    renamed_file: bool,
    generated_file: Option<bool>,
    collapsed: Option<bool>,
    too_large: Option<bool>,
}

impl Change<'_> {
    fn file(self, links: &ReviewLinks) -> Result<File> {
        let status = match links.provider {
            Provider::GitHub => self.status.context("Missing GitHub file status")?,
            Provider::GitLab if self.new_file => Status::Added,
            Provider::GitLab if self.deleted_file => Status::Removed,
            Provider::GitLab if self.renamed_file => Status::Renamed,
            Provider::GitLab => Status::Modified,
        };
        let old_path = self.old_path.unwrap_or(self.new_path);
        let old = path(old_path)?;
        let new = path(self.new_path)?;
        let mut patch = format!("diff --git a/{old} b/{new}\n");
        if status == Status::Renamed {
            ensure!(old != new, "Missing previous filename for rename");
            patch.push_str(&format!("rename from {old}\nrename to {new}\n"));
        } else if status == Status::Copied {
            if self.old_path.is_some() {
                patch.push_str(&format!("Forge: Copied from {old}\n"));
            } else {
                patch.push_str("Forge: Copied file\n");
            }
        }
        let mode = |s: &&str| matches!(*s, "100644" | "100755" | "120000" | "160000");
        let a = self.a_mode.filter(mode);
        let b = self.b_mode.filter(mode);
        if status == Status::Added {
            match b {
                Some(mode) => patch.push_str(&format!("new file mode {mode}\n")),
                None => patch.push_str("Forge: Added file\n"),
            }
        } else if status == Status::Removed {
            match a {
                Some(mode) => patch.push_str(&format!("deleted file mode {mode}\n")),
                None => patch.push_str("Forge: Deleted file\n"),
            }
        } else if let (Some(old), Some(new)) = (a, b) {
            if old != new {
                patch.push_str(&format!("old mode {old}\nnew mode {new}\n"));
            }
        }
        if self.generated_file == Some(true) {
            patch.push_str("Forge: Generated file\n");
        }
        let from = if status == Status::Added {
            "/dev/null".into()
        } else {
            format!("a/{old}")
        };
        let to = if status == Status::Removed {
            "/dev/null".into()
        } else {
            format!("b/{new}")
        };
        let mut counts = None;
        let body = self.diff.unwrap_or_default();
        if self.too_large == Some(true) {
            patch.push_str("Forge: Diff too large — omitted by GitLab\n");
        } else if self.collapsed == Some(true) {
            patch.push_str("Forge: Diff collapsed by GitLab — patch unavailable\n");
        } else if body.starts_with("Binary files ") || body.starts_with("GIT binary patch") {
            patch.push_str(&format!("Binary files {from} and {to} differ\n"));
        } else if body.trim().is_empty() {
            patch.push_str("Forge: No text patch supplied (binary or omitted)\n");
        } else {
            ensure!(
                body.len() <= MAX_BYTES && body.lines().count() <= MAX_LINES,
                "File patch exceeds review size limit"
            );
            patch.push_str(&format!("--- {from}\n+++ {to}\n"));
            let start = patch.len();
            for line in body.lines() {
                safe_text(&mut patch, line, true);
                patch.push('\n');
            }
            let (additions, deletions) =
                hunk_counts(&patch[start..]).context("Invalid or incomplete file patch")?;
            counts = Some((additions, deletions));
            ensure!(
                self.additions.is_none_or(|n| n == additions)
                    && self.deletions.is_none_or(|n| n == deletions),
                "Incomplete file patch from forge"
            );
        }
        let display_path = if status == Status::Removed {
            old.clone()
        } else {
            new.clone()
        };
        Ok(File {
            path: display_path,
            patch,
            counts,
            reference: links.file((old_path, old), (self.new_path, new)),
        })
    }
}

fn path(raw: &str) -> Result<String> {
    ensure!(
        !raw.is_empty() && raw.len() <= 4096,
        "Invalid changed file path"
    );
    let mut text = String::new();
    safe_text(&mut text, raw, false);
    Ok(text)
}

// Keep controls visible during review, without letting a path inject headers
// or a bidirectional override reorder the apparent source text.
fn safe_text(out: &mut String, raw: &str, keep_tabs: bool) {
    for c in raw.chars() {
        let bidi = matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
        if bidi || (c.is_control() && !(keep_tabs && c == '\t')) {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
}

// The viewer uses the ranges for indexing. Reject truncated hunks, bogus
// coordinates and extra file headers rather than silently rendering a subset.
fn hunk_counts(body: &str) -> Option<(usize, usize)> {
    fn range(s: &str) -> Option<usize> {
        let (start, len) = s.split_once(',').unwrap_or((s, "1"));
        let start = start.parse::<u32>().ok()?;
        let len = len.parse::<u32>().ok()?;
        (start.checked_add(len)? < i32::MAX as u32 && (len == 0 || start > 0))
            .then_some(len as usize)
    }
    let (mut old, mut new) = (0usize, 0usize);
    let (mut added, mut deleted) = (0, 0);
    for line in body.lines() {
        if let Some(header) = line.strip_prefix("@@ -") {
            if old != 0 || new != 0 {
                return None;
            }
            let mut parts = header.split_whitespace();
            old = range(parts.next()?)?;
            new = range(parts.next()?.strip_prefix('+')?)?;
            if parts.next()? != "@@" {
                return None;
            }
        } else if line != "\\ No newline at end of file" {
            match line.as_bytes().first()? {
                b' ' => {
                    old = old.checked_sub(1)?;
                    new = new.checked_sub(1)?;
                }
                b'-' => {
                    old = old.checked_sub(1)?;
                    deleted += 1;
                }
                b'+' => {
                    new = new.checked_sub(1)?;
                    added += 1;
                }
                _ => return None,
            }
        }
    }
    (old == 0 && new == 0 && added + deleted > 0).then_some((added, deleted))
}
