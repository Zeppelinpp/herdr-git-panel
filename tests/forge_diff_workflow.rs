use herdr_git_panel::{forge::diff::files, git::Repo};
use serde_json::{json, Value};
use std::{collections::HashMap, env, fs, os::unix::fs::PermissionsExt, process::Command};

fn respond(name: &str, data: Value) {
    fs::write(name, data.to_string()).unwrap();
}

#[test]
fn read_only_forge_diffs() {
    // Only the child sees our fake authenticated CLIs. No git transport is allowed.
    if env::var_os("HERDR_TEST_FORGE_DIFF_CHILD").is_none() {
        let dir = tempfile::tempdir().unwrap();
        for program in ["gh", "glab"] {
            let path = dir.path().join(program);
            fs::write(
                &path,
                r#"#!/bin/sh
printf '%s %s\n' "${0##*/}" "$*" >> invocations
[ "$#" = 6 ] && [ "$1 $2 $4 $5" = 'api --hostname --method GET' ] || exit 1
case "$6" in
  *'&page=1')
    if test -f http-status; then
      echo "glab: HTTP $(cat http-status)" >&2
      echo 'private-token' >&2
      exit 1
    fi
    cat page1 ;;
  */7/changes) cat legacy ;;
  *'&page=2')
    if test -f fail; then echo private-token >&2; exit 1; fi
    if test -f updated; then mv updated detail; fi
    cat page2 ;;
  */7) cat detail ;;
  *) exit 1 ;;
esac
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
            .args(["--exact", "read_only_forge_diffs"])
            .current_dir(dir.path())
            .env_clear()
            .env("HOME", dir.path())
            .env("HERDR_TEST_FORGE_DIFF_CHILD", "1")
            .env("PATH", path)
            .env("GIT_ALLOW_PROTOCOL", "")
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
    assert!(files(&repo, "origin", &hosts, 0).is_err());
    assert!(files(&repo, "work", &HashMap::new(), 7).is_err());
    assert!(!std::path::Path::new("invocations").exists());

    let github = || files(&repo, "origin", &hosts, 7);
    let gitlab = || files(&repo, "work", &hosts, 7);
    // GitLab 13.12 exposes /changes but returns HTTP 404 from /diffs.
    respond("detail", json!({"iid":7,"changes_count":"1"}));
    let mut legacy = json!({
        "iid":7, "overflow":false, "changes_count":"1",
        "changes":[{"new_path":"lib.rs","diff":"@@ -1 +1 @@\n-old\n+new\n"}]
    });
    respond("legacy", legacy.clone());
    fs::write("http-status", "404").unwrap();
    let files = gitlab().unwrap();
    assert_eq!(files.len(), 1);
    assert!(files[0].patch.contains("-old\n+new"));
    assert!(fs::read_to_string("invocations")
        .unwrap()
        .ends_with("/7/changes\n"));

    for (key, value) in [
        ("overflow", json!(true)),
        ("iid", json!(8)),
        ("changes", json!([])),
    ] {
        let original = legacy[key].take();
        legacy[key] = value;
        respond("legacy", legacy.clone());
        assert!(gitlab().is_err(), "invalid legacy field: {key}");
        legacy[key] = original;
    }
    fs::remove_file("invocations").unwrap();
    fs::write("http-status", "403").unwrap();
    let denied = gitlab().unwrap_err().to_string();
    assert!(denied.contains("HTTP 403"));
    assert!(!denied.contains("private-token"));
    assert!(!fs::read_to_string("invocations")
        .unwrap()
        .contains("/changes"));
    fs::remove_file("http-status").unwrap();
    fs::remove_file("invocations").unwrap();

    respond("detail", json!({"iid":7,"changes_count":"7"}));
    respond(
        "page1",
        json!([
            {"old_path":"old name","new_path":"new name","renamed_file":true,"a_mode":"100644","b_mode":"100755","diff":"@@ -1 +1 @@\n-old\n+new"},
            {"new_path":"created.rs","new_file":true,"b_mode":"100644","generated_file":true,"diff":"@@ -0,0 +1 @@\n+text\n"},
            {"new_path":"gone","deleted_file":true,"a_mode":"100644","diff":"@@ -1 +0,0 @@\n-gone"},
            {"new_path":"logo.png","diff":"Binary files a/logo.png and b/logo.png differ"},
            {"new_path":"large","too_large":true,"diff":""},
            {"new_path":"collapsed","collapsed":true,"diff":"@@ -1 +1 @@\n-old"},
            {"new_path":"script","a_mode":"100644","b_mode":"100755","generated_file":null,"diff":""}
        ]),
    );
    let rows = gitlab().unwrap();
    assert_eq!(fs::read_to_string("invocations").unwrap(), concat!(
        "glab api --hostname code.example.com --method GET projects/group%2Fsub%2Frepo/merge_requests/7\n",
        "glab api --hostname code.example.com --method GET projects/group%2Fsub%2Frepo/merge_requests/7/diffs?per_page=100&page=1\n"));
    assert_eq!(rows[0].path, "new name");
    assert_eq!(rows[0].counts, Some((1, 1)));
    assert_eq!(rows[1].counts, Some((1, 0)));
    assert_eq!(rows[3].counts, None);
    assert_eq!(rows[0].patch, "diff --git a/old name b/new name\nrename from old name\nrename to new name\nold mode 100644\nnew mode 100755\n--- a/old name\n+++ b/new name\n@@ -1 +1 @@\n-old\n+new\n");
    assert!(rows[1].patch.contains(
        "new file mode 100644\nForge: Generated file\n--- /dev/null\n+++ b/created.rs\n"
    ));
    assert!(rows[2]
        .patch
        .contains("deleted file mode 100644\n--- a/gone\n+++ /dev/null\n"));
    assert!(rows[3]
        .patch
        .contains("Binary files a/logo.png and b/logo.png differ"));
    assert!(rows[4].patch.contains("Forge: Diff too large"));
    assert!(rows[5].patch.contains("Forge: Diff collapsed"));
    assert!(!rows[5].patch.contains("@@"));
    assert!(rows[6].patch.contains("old mode 100644\nnew mode 100755\n"));
    respond(
        "detail",
        json!({"iid":7,"changes_count":"101","diff_refs":{"head_sha":"a","base_sha":"b"}}),
    );
    let page: Vec<_> = (0..100)
        .map(|i| json!({"new_path":format!("path{i}")}))
        .collect();
    respond("page1", json!(page));
    respond(
        "page2",
        json!([{"new_path":"last","diff":"@@ -1 +1 @@\r\n-old\r\n+new"}]),
    );
    assert!(gitlab().unwrap()[100]
        .patch
        .ends_with("@@ -1 +1 @@\n-old\n+new\n"));
    assert!(fs::read_to_string("invocations")
        .unwrap()
        .contains("/7/diffs?per_page=100&page=2\n"));
    fs::remove_file("invocations").unwrap();

    let detail = json!({"number":7,"changed_files":101,"head":{"sha":"src"},"base":{"sha":"dst"}});
    respond("detail", detail.clone());
    let mut first: Vec<_> = (0..100)
        .map(|i| json!({"filename":format!("file{i}"),"status":"modified"}))
        .collect();
    first[0] = json!({"filename":"name\n\u{1b}.rs","status":"added","patch":"@@ -0,0 +1 @@\n+\tline\u{1b}\u{202e}\n\\ No newline at end of file"});
    first[1] = json!({"filename":"old","status":"removed","patch":"@@ -1 +0,0 @@\n-text"});
    first[2] = json!({"filename":"moved","previous_filename":"original","status":"renamed"});
    first[3] = json!({"filename":"normal","status":"modified","additions":2,"deletions":2,"patch":"@@ -1,2 +1,2 @@\n context\n---comment\n+++comment\n@@ -17 +17 @@ fn test\n-before\n+after"});
    respond("page1", json!(first));
    let last = json!([{"filename":"last","status":"modified","patch":null}]);
    respond("page2", last.clone());
    let rows = github().unwrap();
    assert_eq!(fs::read_to_string("invocations").unwrap(), concat!(
        "gh api --hostname github.com --method GET repos/org/repo/pulls/7\n",
        "gh api --hostname github.com --method GET repos/org/repo/pulls/7/files?per_page=100&page=1\n",
        "gh api --hostname github.com --method GET repos/org/repo/pulls/7/files?per_page=100&page=2\n",
        "gh api --hostname github.com --method GET repos/org/repo/pulls/7\n"));
    assert_eq!(rows.len(), 101);
    assert_eq!(rows[3].counts, Some((2, 2)));
    assert!(!rows[0].path.chars().any(char::is_control));
    assert!(!rows[0].patch.contains(['\u{1b}', '\u{202e}']));
    assert!(rows[0].patch.contains("+\tline\\u{1b}\\u{202e}"));
    assert!(rows[0].patch.contains("--- /dev/null\n+++ b/name"));
    assert!(rows[0].patch.ends_with("\\ No newline at end of file\n"));
    assert!(rows[1].patch.contains("--- a/old\n+++ /dev/null\n"));
    assert!(rows[2]
        .patch
        .contains("rename from original\nrename to moved\n"));
    assert!(rows[3]
        .patch
        .contains("\n---comment\n+++comment\n@@ -17 +17 @@ fn test\n"));
    assert_eq!(rows[100].path, "last");
    assert!(rows[100]
        .patch
        .contains("Forge: No text patch supplied (binary or omitted)"));

    // Never hand back a successful first page on late failures or a moving request.
    fs::write("fail", "").unwrap();
    let err = github().unwrap_err();
    assert!(!format!("{err:#}").contains("private-token"));
    fs::remove_file("fail").unwrap();
    respond("page2", json!([]));
    assert!(github().unwrap_err().to_string().contains("Incomplete"));
    respond("page2", json!([first[1]]));
    assert!(github().unwrap_err().to_string().contains("Duplicate"));
    respond("page2", last);
    let mut changed = detail;
    changed["head"]["sha"] = json!("pushed");
    respond("updated", changed);
    assert!(github()
        .unwrap_err()
        .to_string()
        .contains("changed while loading"));

    respond("detail", json!({"number":7,"changed_files":1}));
    for data in [
        json!({"error":"private-token"}),
        json!([{"filename":"new","status":"renamed"}]),
        json!([{"filename":"bad","status":"modified","patch":"@@ -1 +1 @@\n-old"}]),
        json!([{"filename":"bad","status":"modified","patch":"@@ -1 +1 @@\n-old\n+new","additions":3}]),
        json!([{"filename":"bad","status":"added","patch":"@@ -0,0 +18446744073709551615 @@\n+new"}]),
        json!([{"filename":"huge","status":"added","patch":format!("@@ -0,0 +1,100001 @@\n{}", "+\n".repeat(100001))}]),
    ] {
        respond("page1", data);
        assert!(github().is_err());
    }
    respond("detail", json!({"number":7,"changed_files":2}));
    let body = format!("@@ -0,0 +1 @@\n+{}", "x".repeat(4 * 1024 * 1024));
    respond(
        "page1",
        json!([
            {"filename":"one","status":"added","patch":body},
            {"filename":"two","status":"added","patch":body}
        ]),
    );
    assert!(github().unwrap_err().to_string().contains("8 MiB"));
    fs::remove_file("invocations").unwrap();
    respond("detail", json!({"number":7,"changed_files":3001}));
    assert!(github().unwrap_err().to_string().contains("3000"));
    for count in ["1000+", "", "0"] {
        respond("detail", json!({"iid":7,"changes_count":count}));
        assert!(gitlab().is_err());
    }
    assert!(!fs::read_to_string("invocations").unwrap().contains("?"));
}
