//! `EditorDetector`: finds installed code editors (F-143) by searching `PATH` and the usual
//! install locations of each platform, using only `FileSystemPort` and `EnvPort`. Port of
//! `settings/editor-detector.ts`.

use std::path::Path;
use std::sync::Arc;

use gitaverse_kernel::{CallOptions, Result};
use gitaverse_ports::{EnvPort, FileKind, FileSystemPort, Platform};
use serde::{Deserialize, Serialize};

use crate::command_template::parse_command_template;
use crate::model::ToolKind;
use crate::paths::{is_absolute_path, is_batch_file, join_path, split_path_list};
use crate::tool_presets::presets_for;

/// Where an editor was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EditorSource {
    /// `path`: on `PATH`.
    Path,
    /// `known-location`: a usual install location (or an absolute program of a preset).
    KnownLocation,
}

/// An editor found on this machine (TS `DetectedEditor`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedEditor {
    /// The preset id (`vscode`, `sublime`, ...).
    pub id: String,
    /// Display name.
    pub name: String,
    /// Absolute path of the program.
    pub executable: String,
    /// Argument templates (placeholders `{file}`, `{line}`).
    pub args: Vec<String>,
    /// Where it was found.
    pub source: EditorSource,
}

/// Extra install locations per editor, beyond `PATH`. `~` is the home directory, `%VAR%` an
/// environment variable.
fn known_locations(id: &str, platform: Platform) -> &'static [&'static str] {
    use Platform::{Darwin, Linux, Win32};
    match (id, platform) {
        ("vscode", Linux) => &[
            "/usr/bin/code",
            "/usr/share/code/bin/code",
            "/snap/bin/code",
            "/usr/local/bin/code",
        ],
        ("vscode", Darwin) => &[
            "/Applications/Visual Studio Code.app/Contents/Resources/app/bin/code",
            "/usr/local/bin/code",
            "/opt/homebrew/bin/code",
        ],
        // The `bin\code.cmd` shim is a batch file (never launched); `Code.exe` takes the same
        // options.
        ("vscode", Win32) => &[
            "%LOCALAPPDATA%\\Programs\\Microsoft VS Code\\Code.exe",
            "%ProgramFiles%\\Microsoft VS Code\\Code.exe",
        ],
        ("vscode-insiders", Darwin) => &[
            "/Applications/Visual Studio Code - Insiders.app/Contents/Resources/app/bin/code-insiders",
        ],
        ("vscode-insiders", Win32) => {
            &["%LOCALAPPDATA%\\Programs\\Microsoft VS Code Insiders\\Code - Insiders.exe"]
        }
        ("vscodium", Linux) => &["/usr/bin/codium", "/snap/bin/codium"],
        ("vscodium", Darwin) => &["/Applications/VSCodium.app/Contents/Resources/app/bin/codium"],
        ("vscodium", Win32) => &["%LOCALAPPDATA%\\Programs\\VSCodium\\VSCodium.exe"],
        ("sublime", Linux) => &[
            "/usr/bin/subl",
            "/opt/sublime_text/sublime_text",
            "/snap/bin/subl",
        ],
        ("sublime", Darwin) => &["/Applications/Sublime Text.app/Contents/SharedSupport/bin/subl"],
        ("sublime", Win32) => &["%ProgramFiles%\\Sublime Text\\subl.exe"],
        ("intellij", Linux) => &[
            "/snap/bin/intellij-idea-community",
            "/snap/bin/intellij-idea-ultimate",
            "~/.local/bin/idea",
        ],
        ("intellij", Darwin) => &["/usr/local/bin/idea"],
        ("zed", Linux) => &["~/.local/bin/zed", "/usr/bin/zeditor"],
        ("zed", Darwin) => &["/usr/local/bin/zed"],
        ("notepad-plus-plus", Win32) => &[
            "%ProgramFiles%\\Notepad++\\notepad++.exe",
            "%ProgramFiles(x86)%\\Notepad++\\notepad++.exe",
        ],
        ("textmate", Darwin) => &["/usr/local/bin/mate", "/opt/homebrew/bin/mate"],
        _ => &[],
    }
}

/// Only real executables: batch files (`.cmd`, `.bat`) need `cmd.exe`, which the launcher
/// never uses, so they are not offered even when `PATHEXT` lists them.
const DEFAULT_PATH_EXT: [&str; 2] = [".exe", ".com"];

/// A hit before the preset id and name are added.
struct Hit {
    executable: String,
    args: Vec<String>,
    source: EditorSource,
}

/// `/\.[A-Za-z0-9]+$/`: the program already has an extension.
fn has_extension(executable: &str) -> bool {
    executable.rfind('.').is_some_and(|dot| {
        let ext = executable.get(dot + 1..).unwrap_or("");
        !ext.is_empty() && ext.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}

/// Detects installed editors. Pure over its ports: tests use `InMemoryFileSystem` and
/// `FakeEnv` (TS `EditorDetector`).
pub struct EditorDetector {
    fs: Arc<dyn FileSystemPort>,
    env: Arc<dyn EnvPort>,
}

impl std::fmt::Debug for EditorDetector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EditorDetector").finish_non_exhaustive()
    }
}

impl EditorDetector {
    /// A detector over `fs` and `env`.
    pub fn new(fs: Arc<dyn FileSystemPort>, env: Arc<dyn EnvPort>) -> Self {
        Self { fs, env }
    }

    /// Editors found on `PATH` or in a known location, in preset order (each editor once,
    /// `PATH` hits before known locations). File system errors on a candidate only mean "not
    /// installed there".
    ///
    /// # Errors
    ///
    /// `Cancelled` when `opts.cancel` fires.
    pub async fn detect(&self, opts: &CallOptions) -> Result<Vec<DetectedEditor>> {
        let platform = self.env.platform();
        let path = self.env.get("PATH");
        let dirs = split_path_list(path.as_deref(), self.env.path_separator());
        let exts = self.extensions();
        let mut found = Vec::new();
        for preset in presets_for(ToolKind::Editor, platform) {
            opts.cancel.check()?;
            let hit = self
                .find(
                    preset.id,
                    preset.commands_for(platform),
                    &dirs,
                    &exts,
                    platform,
                    opts,
                )
                .await?;
            if let Some(hit) = hit {
                found.push(DetectedEditor {
                    id: preset.id.to_owned(),
                    name: preset.name.to_owned(),
                    executable: hit.executable,
                    args: hit.args,
                    source: hit.source,
                });
            }
        }
        Ok(found)
    }

    fn extensions(&self) -> Vec<String> {
        if self.env.platform() != Platform::Win32 {
            return vec![String::new()];
        }
        let defaults = || DEFAULT_PATH_EXT.iter().map(|e| (*e).to_owned()).collect();
        let Some(raw) = self
            .env
            .get("PATHEXT")
            .filter(|r| !crate::errors::js_trim(r).is_empty())
        else {
            return defaults();
        };
        let list: Vec<String> = raw
            .split(';')
            .map(|e| crate::errors::js_trim(e).to_lowercase())
            .filter(|e| e == ".exe" || e == ".com")
            .collect();
        if list.is_empty() { defaults() } else { list }
    }

    async fn find(
        &self,
        id: &str,
        templates: &[&str],
        dirs: &[String],
        exts: &[String],
        platform: Platform,
        opts: &CallOptions,
    ) -> Result<Option<Hit>> {
        let mut first_args: Option<Vec<String>> = None;
        for template in templates {
            let Ok(parsed) = parse_command_template(template) else {
                continue;
            };
            let (executable, args) = (parsed.executable, parsed.args);
            if first_args.is_none() {
                first_args = Some(args.clone());
            }
            if platform == Platform::Win32 && is_batch_file(&executable) {
                continue;
            }
            if is_absolute_path(platform, &executable) {
                if self.is_file(&executable).await {
                    return Ok(Some(Hit {
                        executable,
                        args,
                        source: EditorSource::KnownLocation,
                    }));
                }
                continue;
            }
            let names: Vec<String> = if platform == Platform::Win32 && !has_extension(&executable) {
                exts.iter().map(|e| format!("{executable}{e}")).collect()
            } else {
                vec![executable.clone()]
            };
            for dir in dirs {
                opts.cancel.check()?;
                for name in &names {
                    let candidate = join_path(platform, &[dir, name]);
                    if self.is_file(&candidate).await {
                        return Ok(Some(Hit {
                            executable: candidate,
                            args,
                            source: EditorSource::Path,
                        }));
                    }
                }
            }
        }
        let Some(first_args) = first_args else {
            return Ok(None);
        };
        for raw in known_locations(id, platform) {
            opts.cancel.check()?;
            let Some(candidate) = self.expand(raw) else {
                continue;
            };
            if !(platform == Platform::Win32 && is_batch_file(&candidate))
                && self.is_file(&candidate).await
            {
                return Ok(Some(Hit {
                    executable: candidate,
                    args: first_args,
                    source: EditorSource::KnownLocation,
                }));
            }
        }
        Ok(None)
    }

    /// Expands a leading `~` and `%VAR%` references; `None` when a variable is unset.
    fn expand(&self, path: &str) -> Option<String> {
        let home = self.env.home_dir().to_string_lossy().into_owned();
        let mut s = match path.strip_prefix('~') {
            Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => home + rest,
            _ => path.to_owned(),
        };
        let mut out = String::with_capacity(s.len());
        loop {
            let Some(start) = s.find('%') else {
                out.push_str(&s);
                break;
            };
            let after = s.get(start + 1..).unwrap_or("");
            let Some(len) = after.find('%').filter(|n| *n > 0) else {
                // No `%NAME%` starts here (`%%`, or an unmatched `%`): the `%` is literal and
                // the scan goes on after it, as the TS regex scan does.
                out.push_str(s.get(..=start).unwrap_or(""));
                s = after.to_owned();
                continue;
            };
            let name = after.get(..len).unwrap_or("");
            let value = self.env.get(name).filter(|v| !v.is_empty())?;
            out.push_str(s.get(..start).unwrap_or(""));
            out.push_str(&value);
            s = after.get(len + 1..).unwrap_or("").to_owned();
        }
        Some(out)
    }

    async fn is_file(&self, path: &str) -> bool {
        matches!(
            self.fs.stat(Path::new(path), &CallOptions::default()).await,
            Ok(Some(stat)) if stat.kind == FileKind::File
        )
    }
}

#[cfg(test)]
#[path = "editor_detector_tests.rs"]
mod tests;
