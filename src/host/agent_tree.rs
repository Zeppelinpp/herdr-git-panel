//! Resolve the switcher's Space → linked worktree → agent order from one snapshot.
use super::{agent_pane, display_text, AgentPane};
use anyhow::{Context, Result};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct AgentGroup {
    pub root_id: String,
    pub root_label: String,
    pub root_current: bool,
    pub worktree: Option<String>,
    pub current: bool,
}

fn text(value: &Value) -> Option<&str> {
    value.as_str().map(str::trim).filter(|s| !s.is_empty())
}

fn heading(space: &Value, id: &str) -> String {
    let mut label = display_text(text(&space["label"]).unwrap_or(id));
    if let Some(branch) = text(&space["worktree"]["branch"]) {
        if branch != label {
            label.push_str("  ");
            label.push_str(&display_text(branch));
        }
    }
    label
}

fn session_title<'a>(agent: &'a Value, pane: &'a Value, tab: &'a Value) -> Option<&'a str> {
    [
        &agent["tokens"]["thread_title"],
        &pane["tokens"]["thread_title"],
        &agent["tokens"]["omo_task"],
        &pane["tokens"]["omo_task"],
        &agent["title"],
        &pane["title"],
        &agent["terminal_title_stripped"],
        &pane["terminal_title_stripped"],
        &agent["name"],
        &agent["label"],
        &pane["label"],
        &tab["label"],
    ]
    .into_iter()
    .find_map(text)
}

pub(super) fn targets(snapshot: &Value, current: &str) -> Result<Vec<AgentPane>> {
    let agents = snapshot["agents"]
        .as_array()
        .context("Herdr returned no agent list")?;
    let index = |key: &str, id: &str| {
        snapshot[key]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .filter_map(|(order, item)| Some((item[id].as_str()?, (order, item))))
            .collect::<HashMap<_, _>>()
    };
    let spaces = index("workspaces", "workspace_id");
    let tabs = index("tabs", "tab_id");
    let panes = index("panes", "pane_id");
    let mut primaries = HashMap::new();
    // Match by repository identity, even if the primary has no agents.
    for space in snapshot["workspaces"].as_array().into_iter().flatten() {
        let tree = &space["worktree"];
        if tree["is_linked_worktree"] == false {
            if let (Some(repo), Some(id)) = (text(&tree["repo_key"]), text(&space["workspace_id"]))
            {
                primaries.entry(repo).or_insert(id);
            }
        }
    }

    let mut entries = Vec::new();
    let missing = (usize::MAX, &Value::Null);
    for agent in agents {
        let Some(mut target) = agent_pane(agent) else {
            continue;
        };
        let id = target.workspace_id.as_str();
        let (order, space) = spaces.get(id).copied().unwrap_or(missing);
        let tree = &space["worktree"];
        let root_id = if tree["is_linked_worktree"] == true {
            text(&tree["repo_key"])
                .and_then(|repo| primaries.get(repo).copied())
                .unwrap_or(id)
        } else {
            id
        };
        let (root_order, root) = spaces.get(root_id).copied().unwrap_or(missing);
        target.group = AgentGroup {
            root_id: root_id.into(),
            root_label: heading(root, root_id),
            root_current: root_id == current,
            worktree: (id != root_id).then(|| heading(space, id)),
            current: id == current,
        };
        let (_, tab) = tabs.get(target.tab_id.as_str()).copied().unwrap_or(missing);
        let (_, pane) = panes
            .get(target.pane_id.as_str())
            .copied()
            .unwrap_or(missing);
        if let Some(title) = session_title(agent, pane, tab) {
            target.name = display_text(title);
        }
        let tab_number = tab["number"].as_u64().unwrap_or(u64::MAX);
        let key = (
            root_order,
            root_id.to_owned(),
            id != root_id,
            order,
            tab_number,
        );
        entries.push((key, target));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(entries.into_iter().map(|(_, target)| target).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn agent(space: &str, tab: &str, pane: &str) -> Value {
        json!({
            "workspace_id":space, "tab_id":tab, "pane_id":pane, "terminal_id":pane,
            "revision":1, "agent":"pi", "agent_status":"idle"
        })
    }

    #[test]
    fn linked_spaces_follow_their_primary_even_when_only_children_have_agents() {
        let snapshot = json!({
            "workspaces":[
                {"workspace_id":"linked", "label":"Patch", "worktree":{
                    "repo_key":"a", "is_linked_worktree":true, "branch":"fix"
                }},
                {"workspace_id":"solo", "label":"Other", "worktree":{
                    "repo_key":"b", "is_linked_worktree":true
                }},
                {"workspace_id":"main", "label":"Project", "worktree":{
                    "repo_key":"a", "is_linked_worktree":false, "branch":"main"
                }}
            ],
            "tabs":[{"tab_id":"early", "number":1, "label":"Editor"}, {"tab_id":"late", "number":2}],
            "panes":[{"pane_id":"p2", "tokens":{"thread_title":"Review\npatch"}}],
            "agents":[agent("linked", "late", "p2"), agent("solo", "other", "p3"), agent("linked", "early", "p1")]
        });
        let list = targets(&snapshot, "linked").unwrap();
        assert_eq!(list[0].group.root_label, "Other");
        assert_eq!(list[0].group.worktree, None);
        assert!(!list[0].group.current);
        assert_eq!(list[1].group.root_label, "Project  main");
        assert_eq!(list[1].group.worktree.as_deref(), Some("Patch  fix"));
        assert!(list[1].group.current);
        assert_eq!(list[1].name, "Editor");
        assert_eq!(list[2].name, "Review patch");
    }
}
