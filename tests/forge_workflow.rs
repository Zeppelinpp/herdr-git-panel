use herdr_git_panel::{
    forge::{commits, get, list, State},
    git::Repo,
};
use serde_json::json;
use std::{collections::HashMap, env, fs, os::unix::fs::PermissionsExt, process::Command};

#[test]
fn read_only_forge_queries() {
    // Isolate the fake CLI PATH from other tests without changing process globals.
    if env::var_os("HERDR_TEST_FORGE_CHILD").is_none() {
        let dir = tempfile::tempdir().unwrap();
        for program in ["gh", "glab"] {
            let path = dir.path().join(program);
            fs::write(
                &path,
                r#"#!/bin/sh
printf '%s\n' "${0##*/}" "$@" > invocation
if test -f fail; then echo 'private-token' >&2; exit 1; fi
case "$*" in
    *'commits?per_page=100&page=2') exec cat response-page-2.json ;;
esac
cat response.json
"#,
            )
            .unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path = env::join_paths(
            std::iter::once(dir.path().to_owned())
                .chain(env::split_paths(&env::var_os("PATH").unwrap())),
        )
        .unwrap();
        assert!(Command::new(env::current_exe().unwrap())
            .args(["--exact", "read_only_forge_queries"])
            .current_dir(dir.path())
            .env("HERDR_TEST_FORGE_CHILD", "1")
            .env("PATH", path)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .unwrap()
            .success());
        return;
    }
    let repo = Repo {
        path: env::current_dir().unwrap(),
    };
    repo.git(&["init", "--quiet"]).unwrap();
    repo.git(&[
        "remote",
        "add",
        "origin",
        "https://user:secret@github.com/org/repo.git",
    ])
    .unwrap();
    repo.git(&[
        "remote",
        "add",
        "work",
        "git@code.example.com:group/sub/repo.git",
    ])
    .unwrap();
    let hosts = HashMap::from([("code.example.com".into(), "gitlab".into())]);
    let branch = "topic/a+b&c#7";
    let pull = json!({
        "number": 8, "title": "Title\nline\u{1b}", "state": "closed", "merged_at": "2025-03-12T15:00:00Z",
        "user": {"login": "alex\t"}, "head": {"ref": branch, "repo": {"full_name": "org/repo"}},
        "base": {"ref": "main"}, "html_url": "https://github.com/org/repo/pull/8",
        "body": "one\r\ntwo\t\u{7}"
    });
    let mut fork = pull.clone();
    fork["head"]["repo"]["full_name"] = json!("fork/repo");
    let mut other = pull.clone();
    other["head"]["ref"] = json!("other");
    fs::write("response.json", json!([fork, other, pull]).to_string()).unwrap();
    let rows = list(&repo, "origin", &hosts, Some(branch), Some("main")).unwrap();
    assert_eq!(fs::read_to_string("invocation").unwrap(),
        "gh\napi\n--hostname\ngithub.com\n--method\nGET\nrepos/org/repo/pulls?state=all&per_page=30&sort=updated&direction=desc&head=org%3Atopic%2Fa%2Bb%26c%237&base=main\n");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].state, State::Merged);
    assert_eq!(rows[0].title, "Title line ");
    assert_eq!(rows[0].author, "alex ");
    assert_eq!(rows[0].description, "one\ntwo\t ");
    assert_eq!(rows[0].source, branch);
    assert_eq!(rows[0].target, "main");
    let mut closed = pull.clone();
    closed["merged_at"] = json!(null);
    closed["body"] = json!(null);
    fs::write("response.json", closed.to_string()).unwrap();
    let detail = get(&repo, "origin", &hosts, 8).unwrap();
    assert_eq!(detail.state, State::Closed);
    assert!(detail.description.is_empty());
    assert_eq!(
        fs::read_to_string("invocation").unwrap(),
        "gh\napi\n--hostname\ngithub.com\n--method\nGET\nrepos/org/repo/pulls/8\n"
    );
    assert!(get(&repo, "origin", &hosts, 7).is_err());

    let page: Vec<_> = (0..100)
        .map(|n| json!({"sha": format!("{n:040x}"), "commit": {"message": "Subject\n\n**Body**"}}))
        .collect();
    fs::write("response.json", json!(page).to_string()).unwrap();
    let last = json!({"sha": "f".repeat(40), "commit": {"message": "Final\r\nmessage\u{1b}"}});
    fs::write("response-page-2.json", json!([last]).to_string()).unwrap();
    let preview = commits(&repo, "origin", &hosts, 8).unwrap();
    assert!(!preview.limited);
    assert_eq!(preview.entries.len(), 101);
    assert_eq!(preview.entries[0].message, "Subject\n\n**Body**");
    assert_eq!(preview.entries[100].message, "Final\nmessage ");
    assert!(fs::read_to_string("invocation")
        .unwrap()
        .ends_with("repos/org/repo/pulls/8/commits?per_page=100&page=2\n"));

    let mr = json!({
        "id": 342, "iid": 9, "title": "Draft: resolve", "state": "opened", "author": {"username":"lee"},
        "source_project_id": 12, "target_project_id": 12, "source_branch": branch, "target_branch": "stable",
        "description": "notes", "web_url": "https://code.example.com/group/sub/repo/-/merge_requests/9"
    });
    let mut fork = mr.clone();
    fork["source_project_id"] = json!(3);
    fs::write("response.json", json!([fork, mr]).to_string()).unwrap();
    let rows = list(&repo, "work", &hosts, Some(branch), None).unwrap();
    assert_eq!(fs::read_to_string("invocation").unwrap(),
        "glab\napi\n--hostname\ncode.example.com\n--method\nGET\nprojects/group%2Fsub%2Frepo/merge_requests?state=all&per_page=30&scope=all&order_by=updated_at&sort=desc&source_branch=topic%2Fa%2Bb%26c%237\n");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].state, State::Open);
    assert_eq!(rows[0].number, 9);
    assert_eq!(rows[0].author, "lee");
    assert_eq!(rows[0].description, "notes");
    assert_eq!(list(&repo, "work", &hosts, None, None).unwrap().len(), 2);
    assert!(!fs::read_to_string("invocation")
        .unwrap()
        .contains("source_branch"));
    assert!(list(&repo, "work", &hosts, None, Some("release/v2+patch"))
        .unwrap()
        .is_empty());
    assert!(fs::read_to_string("invocation")
        .unwrap()
        .contains("&target_branch=release%2Fv2%2Bpatch"));
    assert!(list(&repo, "work", &hosts, None, Some("bad..target")).is_err());
    fs::write("response.json", mr.to_string()).unwrap();
    assert_eq!(get(&repo, "work", &hosts, 9).unwrap().target, "stable");
    assert_eq!(fs::read_to_string("invocation").unwrap(),
        "glab\napi\n--hostname\ncode.example.com\n--method\nGET\nprojects/group%2Fsub%2Frepo/merge_requests/9\n");

    let commit = json!({"id": "a".repeat(40), "message": "Subject\n\n- [x] Checked"});
    fs::write("response.json", json!([commit]).to_string()).unwrap();
    let preview = commits(&repo, "work", &hosts, 9).unwrap();
    assert_eq!(preview.entries[0].sha, "a".repeat(40));
    assert_eq!(preview.entries[0].message, "Subject\n\n- [x] Checked");
    assert_eq!(fs::read_to_string("invocation").unwrap(),
        "glab\napi\n--hostname\ncode.example.com\n--method\nGET\nprojects/group%2Fsub%2Frepo/merge_requests/9/commits?per_page=100&page=1\n");
    fs::write(
        "response.json",
        json!([{"id": "invalid", "message": "Message"}]).to_string(),
    )
    .unwrap();
    assert!(commits(&repo, "work", &hosts, 9).is_err());

    fs::write("response.json", json!(vec![pull.clone(); 31]).to_string()).unwrap();
    assert_eq!(list(&repo, "origin", &hosts, None, None).unwrap().len(), 30);
    let mut invalid = pull;
    invalid["html_url"] = json!("https://secret@github.com/org/repo/pull/8");
    fs::write("response.json", invalid.to_string()).unwrap();
    assert!(get(&repo, "origin", &hosts, 8).is_err());
    fs::write("response.json", "private-token").unwrap();
    for fail in [false, true] {
        if fail {
            fs::write("fail", "").unwrap();
        }
        let error = list(&repo, "work", &hosts, None, None).unwrap_err();
        assert!(!format!("{error:#}").contains("private-token"));
    }
    fs::remove_file("invocation").unwrap();
    assert!(get(&repo, "origin", &hosts, 0).is_err());
    assert!(commits(&repo, "origin", &hosts, 0).is_err());
    assert!(list(&repo, "origin", &hosts, Some("a..b"), None).is_err());
    assert!(list(&repo, "work", &HashMap::new(), None, None)
        .unwrap_err()
        .to_string()
        .contains("config.json"));
    for url in [
        "git@github.example.com:org/repo",
        "git@github.com:org/../repo",
        "git@gitlab.com:group/name?token=secret",
    ] {
        repo.git(&["remote", "set-url", "origin", url]).unwrap();
        assert!(list(&repo, "origin", &hosts, None, None).is_err());
    }
    assert!(!std::path::Path::new("invocation").exists());
}
