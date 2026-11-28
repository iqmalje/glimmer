//! Read and replace glaze-hud's managed block in GlazeWM's active configuration.

mod block;
#[cfg(test)]
mod tests;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};
use tempfile::NamedTempFile;

/// One workspace name per exact GlazeWM process name, in stable output order.
pub type Assignments = BTreeMap<String, String>;

/// Read only the assignments enclosed by the marker comments.
pub fn read_assignments(config: &str) -> Result<Assignments> {
    if !config.contains(block::BEGIN) && !config.contains(block::END) {
        return Ok(Assignments::new());
    }
    block::Block::locate(config)?.read(config)
}

/// Return the original text with just the managed rules replaced.
pub fn write_assignments(config: &str, assignments: &Assignments) -> Result<String> {
    let block = block::Block::locate(config)?;
    block.read(config)?;
    let output = block.replace(config, assignments)?;
    ensure!(
        read_assignments(&output).ok().as_ref() == Some(assignments),
        "glaze-hud could not read back the rules it would write"
    );
    Ok(output)
}

/// A managed GlazeWM rule has exactly one command, process match and event.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    commands: [String; 1],
    #[serde(rename = "match")]
    matches: [ProcessMatch; 1],
    on: [String; 1],
}

/// The sole match condition permitted in a managed rule.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ProcessMatch {
    window_process: Exact,
}

/// GlazeWM's exact string matcher.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Exact {
    equals: String,
}

impl Rule {
    /// Build a rule whose command GlazeWM can split into arguments without ambiguity.
    fn new(process: &str, workspace: &str) -> Result<Self> {
        ensure!(!process.is_empty(), "empty process name");
        ensure!(
            !workspace.is_empty() && !workspace.contains(char::is_whitespace),
            "GlazeWM requires a single nonempty workspace argument, got {workspace:?}"
        );
        let separator = if workspace.starts_with('-') { '=' } else { ' ' };
        Ok(Self {
            commands: [format!("move --workspace{separator}{workspace}")],
            matches: [ProcessMatch {
                window_process: Exact {
                    equals: process.to_owned(),
                },
            }],
            on: ["manage".into()],
        })
    }

    /// Accept only the command and event that constitute an assignment.
    fn into_assignment(self) -> Result<(String, String)> {
        ensure!(self.on == ["manage"], "managed rule must run on manage");
        let args: Vec<_> = self.commands[0].split_whitespace().collect();
        let workspace = match args.as_slice() {
            ["move", "--workspace", name] if !name.starts_with('-') => *name,
            ["move", option] => option
                .strip_prefix("--workspace=")
                .context("expected --workspace")?,
            _ => bail!("expected a single move --workspace command"),
        };
        let [condition] = self.matches;
        let app = condition.window_process.equals;
        ensure!(
            !app.is_empty() && !workspace.is_empty(),
            "empty process or workspace name"
        );
        Ok((app, workspace.to_owned()))
    }
}

/// The GlazeWM configuration selected at launch or by a later config change.
pub struct RulesFile {
    path: PathBuf,
}

impl RulesFile {
    /// Select a particular config, including a path reported by `user_config_changed`.
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// Select the configuration using the GlazeWM override or the Windows user profile.
    pub fn from_env() -> Result<Self> {
        Self::from_paths(
            env::var_os("GLAZEWM_CONFIG_PATH").map(PathBuf::from),
            env::var_os("USERPROFILE").map(PathBuf::from),
        )
    }

    /// Resolve explicit environment values without requiring process-wide environment changes.
    pub fn from_paths(config_path: Option<PathBuf>, user_profile: Option<PathBuf>) -> Result<Self> {
        let path = config_path
            .or_else(|| user_profile.map(|p| p.join(".glzr/glazewm/config.yaml")))
            .context("neither GLAZEWM_CONFIG_PATH nor USERPROFILE is set")?;
        Ok(Self::new(path))
    }

    /// Return the path of the active config.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Load the current board assignments from disk.
    pub fn read(&self) -> Result<Assignments> {
        read_assignments(&self.load_text()?)
    }

    /// The workspaces the config declares, in its order, as (name, label): GlazeWM keeps an
    /// inactive one out of its queries, but a window rule can still move apps there.
    pub fn workspaces(&self) -> Result<Vec<(String, String)>> {
        let config: serde_yaml_ng::Value = serde_yaml_ng::from_str(&self.load_text()?)
            .with_context(|| format!("parsing {}", self.path.display()))?;
        // A name may be written unquoted, as a number.
        let text = |v: &serde_yaml_ng::Value| match v {
            serde_yaml_ng::Value::String(s) => Some(s.clone()),
            serde_yaml_ng::Value::Number(n) => Some(n.to_string()),
            _ => None,
        };
        let listed = config["workspaces"].as_sequence().into_iter().flatten();
        Ok(listed
            .filter_map(|w| {
                let name = text(&w["name"])?;
                Some((name.clone(), text(&w["display_name"]).unwrap_or(name)))
            })
            .collect())
    }

    /// Read the latest file so manual edits made while the board is open survive a save.
    fn load_text(&self) -> Result<String> {
        fs::read_to_string(&self.path).with_context(|| format!("reading {}", self.path.display()))
    }

    /// Back up and install the rules, then ask the caller to reload GlazeWM.
    /// A reload error restores the backed-up bytes, reloads again, and returns the error, unless
    /// another writer changed the file meanwhile: then it stays as they left it, a conflict.
    /// Symlinks are followed, but a hard-linked config is replaced and loses its link.
    pub fn save(
        &self,
        assignments: &Assignments,
        mut reload: impl FnMut() -> Result<()>,
    ) -> Result<()> {
        // Keep concurrent board saves from interleaving their backups and reload replies.
        static SAVE: Mutex<()> = Mutex::new(());
        let _guard = SAVE
            .lock()
            .map_err(|_| anyhow::anyhow!("interrupted rules save"))?;
        // Renaming over a symlink would replace the link instead of the file it points to.
        let path = fs::canonicalize(&self.path)
            .with_context(|| format!("resolving {}", self.path.display()))?;
        let original = self.load_text()?;
        let updated = write_assignments(&original, assignments)?;
        let backup = path.with_added_extension("glaze-hud.bak");
        atomic_write(&backup, &original)?;
        ensure!(
            self.load_text()? == original,
            "{} changed while saving; nothing was written",
            self.path.display()
        );
        atomic_write(&path, &updated)?;
        if let Err(error) = reload() {
            // shortcut: compare-then-replace still races a writer in between, upgrade to a file lock if that bites.
            ensure!(
                self.load_text()? == updated,
                "reload failed ({error:#}) and {} changed since glaze-hud wrote it, so it was \
                 left as is; the original is in {}",
                path.display(),
                backup.display()
            );
            atomic_write(&path, &original)
                .or_else(|_| fs::write(&path, &original).context("writing in place"))
                .with_context(|| {
                    format!(
                        "reload failed ({error:#}) and restoring the backup failed; \
                         copy {} over {} by hand",
                        backup.display(),
                        path.display()
                    )
                })?;
            reload().with_context(|| {
                format!("reload failed ({error:#}) and reloading the restored backup failed")
            })?;
            return Err(error);
        }
        Ok(())
    }
}

/// Persist a fully written sibling temp file over the destination in one rename.
fn atomic_write(path: &Path, text: &str) -> Result<()> {
    let parent = path.parent().context("config path has no parent")?;
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    let mut temp = NamedTempFile::new_in(parent).context("creating sibling temp file")?;
    temp.write_all(text.as_bytes())
        .context("writing temp file")?;
    temp.as_file().sync_all().context("flushing temp file")?;
    // Windows refuses the rename while any process, even a scanner, has the file open.
    for _ in 1..10 {
        match temp.persist(path) {
            Ok(_) => return Ok(()),
            Err(error) if is_transient_lock(&error.error) => {
                temp = error.file;
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(error) => {
                return Err(error).with_context(|| format!("replacing {}", path.display()));
            }
        }
    }
    temp.persist(path)
        .with_context(|| format!("replacing {}", path.display()))?;
    Ok(())
}

/// Report access-denied and sharing-violation errors, which clear once the other handle closes.
fn is_transient_lock(error: &std::io::Error) -> bool {
    const ERROR_SHARING_VIOLATION: i32 = 32;
    error.kind() == std::io::ErrorKind::PermissionDenied
        || error.raw_os_error() == Some(ERROR_SHARING_VIOLATION)
}
