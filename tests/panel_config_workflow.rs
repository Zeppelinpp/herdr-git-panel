use std::{fs, os::unix::fs::PermissionsExt, process::Command};

#[test]
fn diff_mode_defaults_to_unified_and_accepts_the_documented_names() {
    use herdr_git_panel::host::{Config, DiffMode};

    for (settings, expected) in [
        ("{}", DiffMode::Unified),
        (r#"{"diff_mode":"unified"}"#, DiffMode::Unified),
        (r#"{"diff_mode":"side-by-side"}"#, DiffMode::SideBySide),
    ] {
        let config: Config = serde_json::from_str(settings).unwrap();
        assert_eq!(config.diff_mode, expected);
    }
    let defaults = serde_json::to_value(Config::default()).unwrap();
    assert_eq!(defaults["diff_mode"], "unified");
}

#[test]
fn toggle_applies_split_settings_and_rejects_invalid_config_before_opening() {
    let root = tempfile::tempdir().unwrap();
    let repo = root.path().join("repo");
    fs::create_dir(&repo).unwrap();
    assert!(Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(&repo)
        .status()
        .unwrap()
        .success());

    // Exercise the real toggle entrypoint without changing a running Herdr session.
    let herdr = root.path().join("herdr");
    fs::write(
        &herdr,
        r#"#!/bin/sh
case "$1 $2" in
  'pane get') printf '{"result":{"pane":{"tab_id":"w1:t1","workspace_id":"w1","cwd":"%s"}}}\n' "$TEST_REPO" ;;
  'pane list') printf '{"result":{"panes":[]}}\n' ;;
  'plugin pane') printf '%s\n' "$@" > "$TEST_OPEN_ARGS"; printf '{"result":{"plugin_pane":{"pane":{"pane_id":"w1:p2"}}}}\n' ;;
  'pane resize') printf '%s\n' "$@" > "$TEST_RESIZE_ARGS"; printf '{"result":{"resize":{"changed":true}}}\n' ;;
  *) exit 1 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&herdr, fs::Permissions::from_mode(0o755)).unwrap();
    let config = root.path().join("config.json");
    let open_args = root.path().join("open-args");
    let resize_args = root.path().join("resize-args");
    for (settings, expected) in [
        ("{}", Ok(("right", Some(("w1:p1", "right", 0.2))))),
        (
            r#"{"direction":"down","panel_ratio":0.1}"#,
            Ok(("down", Some(("w1:p1", "down", 0.4)))),
        ),
        (
            r#"{"direction":"right","panel_ratio":0.9}"#,
            Ok(("right", Some(("w1:p2", "left", 0.4)))),
        ),
        (
            r#"{"direction":"down","panel_ratio":0.65}"#,
            Ok(("down", Some(("w1:p2", "up", 0.15)))),
        ),
        (r#"{"panel_ratio":0.5}"#, Ok(("right", None))),
        (
            r#"{"diff_mode":"invalid"}"#,
            Err("expected `unified` or `side-by-side`"),
        ),
        (
            r#"{"direction":"left"}"#,
            Err("direction must be right or down"),
        ),
        (
            r#"{"direction":"up"}"#,
            Err("direction must be right or down"),
        ),
        (
            r#"{"direction":"invalid"}"#,
            Err("direction must be right or down"),
        ),
        (
            r#"{"panel_ratio":0.09}"#,
            Err("panel_ratio must be between 0.1 and 0.9 inclusive"),
        ),
        (
            r#"{"panel_ratio":0.91}"#,
            Err("panel_ratio must be between 0.1 and 0.9 inclusive"),
        ),
    ] {
        fs::write(&config, settings).unwrap();
        let _ = fs::remove_file(&open_args);
        let _ = fs::remove_file(&resize_args);
        let output = Command::new(env!("CARGO_BIN_EXE_herdr-git-panel"))
            .arg("toggle")
            .env("HERDR_ENV", "1")
            .env("HERDR_BIN_PATH", &herdr)
            .env("HERDR_PLUGIN_CONFIG_DIR", root.path())
            .env("HERDR_PLUGIN_STATE_DIR", root.path().join("state"))
            .env(
                "HERDR_PLUGIN_CONTEXT_JSON",
                r#"{"focused_pane_id":"w1:p1"}"#,
            )
            .env("HERDR_SOCKET_PATH", root.path().join("unused.sock"))
            .env("TEST_REPO", &repo)
            .env("TEST_OPEN_ARGS", &open_args)
            .env("TEST_RESIZE_ARGS", &resize_args)
            .output()
            .unwrap();
        match expected {
            Ok((direction, resize)) => {
                assert!(output.status.success(), "{settings}: {output:?}");
                let arguments = fs::read_to_string(&open_args).unwrap();
                let arguments: Vec<_> = arguments.lines().collect();
                assert!(arguments.contains(&"--focus"));
                assert!(arguments
                    .windows(2)
                    .any(|pair| pair == ["--direction", direction]));
                assert!(arguments
                    .windows(2)
                    .any(|pair| pair == ["--env", "GIT_PANEL_SOURCE_PANE=w1:p1"]));
                if let Some((pane, direction, amount)) = resize {
                    let arguments = fs::read_to_string(&resize_args).unwrap();
                    let arguments: Vec<_> = arguments.lines().collect();
                    assert_eq!(arguments.len(), 8);
                    assert_eq!(
                        arguments[..7],
                        [
                            "pane",
                            "resize",
                            "--pane",
                            pane,
                            "--direction",
                            direction,
                            "--amount"
                        ]
                    );
                    let actual: f64 = arguments[7].parse().unwrap();
                    assert!((actual - amount).abs() < 1e-6, "{settings}: {actual}");
                } else {
                    assert!(!resize_args.exists(), "an even split should not be resized");
                }
            }
            Err(error) => {
                assert!(!output.status.success(), "{settings}: {output:?}");
                assert!(String::from_utf8_lossy(&output.stderr).contains(error));
                assert!(!open_args.exists(), "invalid config opened a pane");
                assert!(!resize_args.exists(), "invalid config resized a pane");
            }
        }
    }
}
