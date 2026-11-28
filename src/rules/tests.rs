use super::*;
use anyhow::{Result, bail};
use serde_yaml_ng::{Value, from_str};
use std::{fs, path::PathBuf};
use tempfile::tempdir;

/// Assign two processes, including characters significant to YAML and command arguments.
fn assignments() -> Assignments {
    [
        ("chrome".into(), "1".into()),
        ("editor: #1".into(), "Work:#2".into()),
    ]
    .into()
}

/// Check the actual GlazeWM rule shape independently of the reader.
#[test]
fn assignments_round_trip_as_exact_manage_rules() {
    let text = write_assignments("window_rules:\n", &assignments()).unwrap();
    let doc: Value = from_str(&text).unwrap();
    let rules = doc["window_rules"].as_sequence().unwrap();
    assert_eq!(rules.len(), 2);
    let expected: Value = from_str(
        "{commands: ['move --workspace 1'], match: [{window_process: {equals: chrome}}], on: [manage]}",
    ).unwrap();
    assert_eq!(rules[0], expected);
    assert_eq!(read_assignments(&text).unwrap(), assignments());
    assert_eq!(write_assignments(&text, &assignments()).unwrap(), text);
    let cleared = write_assignments(&text, &Assignments::new()).unwrap();
    assert!(
        from_str::<Value>(&cleared).unwrap()["window_rules"]
            .as_sequence()
            .unwrap()
            .is_empty()
    );
    assert_eq!(read_assignments(&cleared).unwrap(), Assignments::new());
    assert_eq!(
        read_assignments(&write_assignments(&cleared, &assignments()).unwrap()).unwrap(),
        assignments()
    );
}

/// Keep the original marker lines and all surrounding bytes, including BOM, CRLF and EOF.
#[test]
fn preserves_bytes_around_an_existing_block() {
    let prefix =
        "\u{feff}window_rules: # café\r\n    - commands: [ignore]\r\n    # glaze-hud:begin  \r\n";
    let body = "    - commands: ['move --workspace 3']\r\n      on: [manage]\r\n      match: [{window_process: {equals: slack}}]\r\n";
    let suffix = "    # glaze-hud:end \r\n    - commands: [ignore] # mine\r\nworkspaces: []";
    let original = format!("{prefix}{body}{suffix}");
    assert_eq!(
        read_assignments(&original).unwrap(),
        [("slack".into(), "3".into())].into()
    );
    let edited = write_assignments(&original, &assignments()).unwrap();
    assert!(edited.starts_with(prefix));
    assert!(edited.ends_with(suffix));
    assert!(!edited.replace("\r\n", "").contains('\n'));
    assert_eq!(read_assignments(&edited).unwrap(), assignments());
}

/// Insert after the last hand-written item, respecting indentationless YAML sequences.
#[test]
fn inserts_missing_markers_inside_existing_list() {
    for indent in ["", "  ", "    "] {
        let prefix = format!("window_rules: # hand-written\n{indent}- commands: [ignore]\n");
        let suffix = "# next section\nkeybindings: []\n";
        let original = format!("{prefix}{suffix}");
        assert!(read_assignments(&original).unwrap().is_empty());
        let edited = write_assignments(&original, &assignments()).unwrap();
        assert!(edited.starts_with(&prefix) && edited.ends_with(suffix));
        assert_eq!(
            from_str::<Value>(&edited).unwrap()["window_rules"]
                .as_sequence()
                .unwrap()
                .len(),
            3
        );
        assert_eq!(read_assignments(&edited).unwrap(), assignments());
    }
}

/// An explicit flow list also retains its original brackets, items and inline comment.
#[test]
fn appends_to_flow_sequences() {
    for items in ["", "{commands: [ignore]}", "{commands: [ignore]},"] {
        let prefix = format!("window_rules: [{items}");
        let suffix = "] # custom\n";
        let edited = write_assignments(&format!("{prefix}{suffix}"), &assignments()).unwrap();
        assert!(edited.starts_with(&prefix) && edited.ends_with(suffix));
        assert_eq!(
            from_str::<Value>(&edited).unwrap()["window_rules"]
                .as_sequence()
                .unwrap()
                .len(),
            if items.is_empty() { 2 } else { 3 }
        );
        assert_eq!(read_assignments(&edited).unwrap(), assignments());
        let cleared = write_assignments(&edited, &Assignments::new()).unwrap();
        assert!(read_assignments(&cleared).unwrap().is_empty());
        assert!(from_str::<Value>(&cleared).is_ok());
    }
}

/// Inline root mappings can contain or acquire a window_rules list.
#[test]
fn supports_inline_config_mappings() {
    for original in [
        "{}",
        "{other: true}",
        "{other: true, window_rules: [], more: 3}",
    ] {
        let edited = write_assignments(original, &assignments()).unwrap();
        let before: Value = from_str(original).unwrap();
        let after: Value = from_str(&edited).unwrap();
        assert_eq!(after["other"], before["other"]);
        assert_eq!(after["more"], before["more"]);
        assert_eq!(read_assignments(&edited).unwrap(), assignments());
    }
}

/// GlazeWM splits command arguments on whitespace, with no shell quoting.
#[test]
fn rejects_workspace_names_that_cannot_be_one_command_argument() {
    let input = [("editor".into(), "two words".into())].into();
    assert!(write_assignments("window_rules: []", &input).is_err());
}

/// Literal text and nested keys are outside the top-level rules list.
#[test]
fn creates_missing_list_without_touching_other_sections() {
    let original =
        "other:\n  window_rules: []\n  note: |\n    # glaze-hud:begin\n    # glaze-hud:end";
    let edited = write_assignments(original, &assignments()).unwrap();
    assert!(edited.contains(original));
    assert_eq!(
        from_str::<Value>(&edited).unwrap()["other"],
        from_str::<Value>(original).unwrap()["other"]
    );
    assert_eq!(read_assignments(&edited).unwrap(), assignments());
}

/// The last line of a literal may look exactly like a marker but is still rule data.
#[test]
fn appends_after_a_multiline_hand_written_rule() {
    let original =
        "window_rules:\n  - commands:\n      - |-\n        custom\n        # glaze-hud:begin\n";
    let edited = write_assignments(original, &assignments()).unwrap();
    assert!(edited.starts_with(original));
    assert_eq!(
        from_str::<Value>(original).unwrap()["window_rules"][0],
        from_str::<Value>(&edited).unwrap()["window_rules"][0]
    );
    assert_eq!(read_assignments(&edited).unwrap(), assignments());
}

/// Syntax in unrelated sections does not participate in decoding assignments.
#[test]
fn reads_the_managed_block_in_isolation() {
    let config = write_assignments("window_rules:\n", &assignments()).unwrap();
    let config = format!("{config}custom: [unfinished\n");
    assert_eq!(read_assignments(&config).unwrap(), assignments());
}

/// Broken ownership and unexpected or duplicate rules must never be overwritten.
#[test]
fn rejects_malformed_blocks_on_read_and_write() {
    let rule = "  - commands: ['move --workspace 1']\n    match: [{window_process: {equals: code}}]\n    on: [manage]\n";
    for body in [
        "  # glaze-hud:begin\n".to_string(),
        "  # glaze-hud:end\n".to_string(),
        "  # glaze-hud:end\n  # glaze-hud:begin\n".to_string(),
        "  # glaze-hud:begin\n  # glaze-hud:begin\n  # glaze-hud:end\n".to_string(),
        "  # glaze-hud:begin\nkeybindings: []\n  # glaze-hud:end\n".to_string(),
        format!("  # glaze-hud:begin\n{rule}{rule}  # glaze-hud:end\n"),
        format!("  # glaze-hud:begin\n{rule}    extra: true\n  # glaze-hud:end\n"),
        format!(
            "  # glaze-hud:begin\n{}  # glaze-hud:end\n",
            rule.replace("workspace 1']", "workspace 1', 'close']")
        ),
        "  - commands: [ignore]\n  # glaze-hud:begin\n  # glaze-hud:end\n    on: [manage]\n"
            .to_string(),
        format!(
            "  # glaze-hud:begin\n{}  # glaze-hud:end\n",
            rule.replace("equals:", "regex:")
        ),
        format!(
            "  # glaze-hud:begin\n{}  # glaze-hud:end\n",
            rule.replace("workspace 1", "workspace 1 --direction left")
        ),
        "  # glaze-hud:begin\n  - commands: [\n  # glaze-hud:end\n".to_string(),
    ] {
        let original = format!("window_rules:\n{body}");
        assert!(read_assignments(&original).is_err(), "{original}");
        assert!(
            write_assignments(&original, &Assignments::new()).is_err(),
            "{original}"
        );
    }
}

/// Resolve both launch paths without changing the process environment.
#[test]
fn selects_the_active_config_path() {
    let profile = PathBuf::from("user");
    let config = RulesFile::from_paths(None, Some(profile.clone())).unwrap();
    assert_eq!(config.path(), profile.join(".glzr/glazewm/config.yaml"));
    let custom = PathBuf::from("custom.yaml");
    assert_eq!(
        RulesFile::from_paths(Some(custom.clone()), None)
            .unwrap()
            .path(),
        custom
    );
}

/// The callback sees the installed config and, after a failure, the restored original.
#[test]
fn failed_reload_restores_the_latest_backup_and_reloads_again() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("custom.yaml");
    let backup = dir.path().join("custom.yaml.glaze-hud.bak");
    fs::write(&path, "# first revision\n")?;
    let config = RulesFile::from_paths(Some(path.clone()), None)?;
    config.save(&assignments(), || Ok(()))?;
    assert_eq!(fs::read_to_string(&backup)?, "# first revision\n");
    let before = fs::read_to_string(&path)? + "# manual edit after save\n";
    fs::write(&path, &before)?;
    let mut calls = 0;
    let error = config
        .save(&Assignments::new(), || {
            calls += 1;
            if calls == 1 {
                assert!(config.read()?.is_empty());
                bail!("GlazeWM rejected this config");
            }
            assert_eq!(fs::read_to_string(&path)?, before);
            Ok(())
        })
        .unwrap_err();
    assert!(format!("{error:#}").contains("GlazeWM rejected"));
    assert_eq!(calls, 2);
    assert_eq!(fs::read_to_string(&backup)?, before);
    assert_eq!(fs::read_to_string(&path)?, before);
    assert_eq!(fs::read_dir(dir.path())?.count(), 2);
    Ok(())
}

/// A hand edit made while GlazeWM was replying survives a rejected reload, reported as a conflict.
#[test]
fn rollback_leaves_a_config_edited_during_the_reload() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("config.yaml");
    fs::write(&path, "window_rules: []\n")?;
    let config = RulesFile::new(path.clone());
    let edited = "window_rules: []\n# edited by hand\n";
    let mut calls = 0;
    let error = config
        .save(&assignments(), || {
            calls += 1;
            fs::write(&path, edited)?;
            bail!("GlazeWM rejected this config");
        })
        .unwrap_err();
    assert!(format!("{error:#}").contains("changed"), "{error:#}");
    assert_eq!(calls, 1, "no second reload of a file glaze-hud didn't restore");
    assert_eq!(fs::read_to_string(&path)?, edited);
    Ok(())
}

/// Reject malformed input before making a backup or invoking the caller.
#[test]
fn malformed_save_leaves_config_and_backup_alone() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("config.yaml");
    let original = "window_rules:\n  # glaze-hud:begin\n";
    fs::write(&path, original)?;
    let config = RulesFile::from_paths(Some(path.clone()), None)?;
    assert!(
        config
            .save(&assignments(), || panic!("unexpected reload"))
            .is_err()
    );
    assert_eq!(fs::read_to_string(&path)?, original);
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}

/// A real config-change event selects the file used by the board.
#[test]
fn follows_config_path_from_the_bridge() -> Result<()> {
    use crate::{Core, bridge, fake_glazewm::FakeGlazeWm};
    use std::{sync::mpsc, time::Duration};

    let dir = tempdir()?;
    let path = dir.path().join("loaded.yaml");
    fs::write(
        &path,
        write_assignments("window_rules: []", &assignments())?,
    )?;
    let fake = FakeGlazeWm::start();
    let (tx, rx) = mpsc::channel();
    let (_commands, handle) = bridge::spawn(fake.url(), move |event| {
        let _ = tx.send(event);
    })?;
    let timeout = Duration::from_secs(5);
    let mut core = Core::default();
    core.apply(rx.recv_timeout(timeout)?, Duration::ZERO);
    fake.set_monitors(vec![crate::fake_glazewm::monitor(
        "m",
        "screen",
        (0, 0, 1920, 1080),
        true,
        vec![],
    )]);
    fake.push_event(serde_json::json!({"eventType": "user_config_changed", "configPath": path}));
    core.apply(rx.recv_timeout(timeout)?, Duration::ZERO);
    assert_eq!(core.rules_file()?.path(), path);
    assert_eq!(core.rules_file()?.read()?, assignments());
    core.apply(rx.recv_timeout(timeout)?, Duration::ZERO);
    assert_eq!(core.snapshot().unwrap().monitors.len(), 1);
    fake.push_event(serde_json::json!({"eventType": "application_exiting"}));
    handle.join().unwrap();
    Ok(())
}

/// The writer never returns a config whose managed block it cannot read back.
#[test]
fn refuses_output_it_cannot_read_back() {
    assert!(write_assignments("? window_rules\n: - commands: [ignore]\n", &assignments()).is_err());
}

/// Appending after a trailing block scalar must not change that scalar's value.
#[test]
fn refuses_appends_that_would_change_a_final_block_scalar() {
    for original in [
        "window_rules:\n  - commands:\n      - |\n        custom",
        "window_rules:\n  - commands:\n      - |+\n        custom\n\n\nkeybindings: []\n",
    ] {
        assert!(
            write_assignments(original, &assignments()).is_err(),
            "{original}"
        );
    }
    for kept in [
        "window_rules:\n  - commands:\n      - |\n        custom\n",
        "window_rules:\n  - commands:\n      - |-\n        custom",
    ] {
        assert!(write_assignments(kept, &assignments()).is_ok(), "{kept}");
    }
}

/// Scanners and GlazeWM briefly hold the config open; a save still lands, and so does a rollback.
#[cfg(windows)]
#[test]
fn saves_and_restores_while_the_config_is_held_open() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("config.yaml");
    let original = "window_rules:\n  - commands: [ignore]\n";
    fs::write(&path, original)?;
    let config = RulesFile::new(path.clone());
    let reader = fs::File::open(&path)?;
    let release = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(150));
        drop(reader);
    });
    config.save(&assignments(), || Ok(()))?;
    release.join().unwrap();
    assert_eq!(config.read()?, assignments());

    let saved = fs::read_to_string(&path)?;
    let mut held = None;
    let error = config
        .save(&Assignments::new(), || {
            if held.is_none() {
                held = Some(fs::File::open(&path)?);
                bail!("GlazeWM rejected this config");
            }
            Ok(())
        })
        .unwrap_err();
    assert!(format!("{error:#}").contains("GlazeWM rejected"));
    assert_eq!(fs::read_to_string(&path)?, saved);
    Ok(())
}

/// A symlinked config keeps its link; the save lands in the file it points to.
#[test]
fn saves_through_a_symlinked_config() -> Result<()> {
    let dir = tempdir()?;
    let target = dir.path().join("dotfiles.yaml");
    let link = dir.path().join("config.yaml");
    fs::write(&target, "window_rules: []\n")?;
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_file(&target, &link);
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(&target, &link);
    if linked.is_err() {
        // Creating symlinks on Windows needs Developer Mode or an elevated shell.
        return Ok(());
    }
    RulesFile::new(link.clone()).save(&assignments(), || Ok(()))?;
    assert!(fs::symlink_metadata(&link)?.file_type().is_symlink());
    assert_eq!(
        read_assignments(&fs::read_to_string(&target)?)?,
        assignments()
    );
    Ok(())
}
