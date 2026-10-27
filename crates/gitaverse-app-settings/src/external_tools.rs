//! `ExternalToolsService`: launches the user's diff tool, merge tool, editor, terminal and file
//! manager from presets or custom command templates (F-036, F-097, F-137, F-143). Port of
//! `settings/external-tools-service.ts`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{EnvPort, ExternalLauncherPort, FileSystemPort, LaunchRequest, ProcessExit};

use crate::command_template::{LaunchCommand, LaunchCommandBuilder, LaunchContext, ParsedTemplate};
use crate::editor_detector::EditorDetector;
use crate::errors::{fail, invalid, js_prefix};
use crate::model::{TOOL_KINDS, ToolKind};
use crate::paths::{is_absolute_path, is_batch_file};
use crate::settings_service::{SettingsReadOptions, SettingsService};
use crate::tool_presets::{ToolPreset, default_preset_id, find_preset, presets_for};

/// Dependencies of [`ExternalToolsService`] (TS `ExternalToolsDeps`).
#[derive(Clone)]
pub struct ExternalToolsDeps {
    /// Where `tools.<kind>` is read.
    pub settings: Arc<SettingsService>,
    /// Starts the programs.
    pub launcher: Arc<dyn ExternalLauncherPort>,
    /// The platform.
    pub env: Arc<dyn EnvPort>,
    /// Checks absolute programs exist.
    pub fs: Arc<dyn FileSystemPort>,
    /// Needed for `tools.editor = auto`.
    pub editors: Option<Arc<EditorDetector>>,
}

impl std::fmt::Debug for ExternalToolsDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExternalToolsDeps")
            .field("editors", &self.editors.is_some())
            .finish_non_exhaustive()
    }
}

/// What a successful launch reports (TS `LaunchResult`: the `LaunchedTool` fields plus the kind,
/// preset and command).
pub struct LaunchResult {
    /// OS process id when known.
    pub pid: Option<u32>,
    /// Resolves when the program ends; never fails.
    pub exit: BoxFuture<'static, ProcessExit>,
    /// The tool kind.
    pub kind: ToolKind,
    /// The preset id, or `custom`.
    pub preset: String,
    /// What was started.
    pub command: LaunchCommand,
}

impl std::fmt::Debug for LaunchResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LaunchResult")
            .field("pid", &self.pid)
            .field("kind", &self.kind)
            .field("preset", &self.preset)
            .field("command", &self.command)
            .finish_non_exhaustive()
    }
}

/// A command a launch tries.
enum Source {
    Template(String),
    Parsed(ParsedTemplate),
}

struct Candidate {
    preset: String,
    source: Source,
}

impl Candidate {
    fn build(&self, ctx: &LaunchContext) -> Result<LaunchCommand> {
        let builder = match &self.source {
            Source::Template(t) => LaunchCommandBuilder::new().template(t),
            Source::Parsed(p) => LaunchCommandBuilder::new().parsed(p.clone()),
        };
        builder.context(ctx.clone()).build()
    }
}

fn unknown_preset(kind: ToolKind, preset: &str) -> AppError {
    invalid(
        Message::new(
            "error.settings.tool-preset",
            "There is no {kind} preset \"{preset}\".",
        )
        .with_param("kind", kind.as_str())
        .with_param("preset", js_prefix(preset, 50)),
    )
}

/// Resolves and starts external tools (TS `ExternalToolsService`).
pub struct ExternalToolsService {
    d: ExternalToolsDeps,
}

impl std::fmt::Debug for ExternalToolsService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExternalToolsService")
            .finish_non_exhaustive()
    }
}

impl ExternalToolsService {
    /// A service over `deps`.
    pub fn new(deps: ExternalToolsDeps) -> Self {
        Self { d: deps }
    }

    /// The presets available on this platform, for one kind or all.
    pub fn presets(&self, kind: Option<ToolKind>) -> Vec<&'static ToolPreset> {
        let platform = self.d.env.platform();
        let kinds: Vec<ToolKind> = kind.map_or_else(|| TOOL_KINDS.to_vec(), |k| vec![k]);
        kinds
            .into_iter()
            .flat_map(|k| presets_for(k, platform))
            .collect()
    }

    /// The commands a launch would try, best first, without starting anything (for previews
    /// and tests).
    ///
    /// # Errors
    ///
    /// `Unsupported` for diff and merge with `auto` (use git's configured tool) or a preset
    /// unavailable on this platform, `NotFound` when `auto` finds no editor, `InvalidArgument`
    /// for an unknown preset or an invalid context, `Cancelled`.
    pub async fn resolve(
        &self,
        kind: ToolKind,
        ctx: &LaunchContext,
        opts: &CallOptions,
    ) -> Result<Vec<LaunchCommand>> {
        let candidates = self.candidates(kind, ctx, opts).await?;
        candidates.iter().map(|c| c.build(ctx)).collect()
    }

    /// Starts the tool configured for `kind` (`tools.<kind>`, with the repository's override
    /// when `ctx.repo` is set). Candidate programs are tried in order until one starts. A
    /// launch never waits for the tool: await `exit` for merge tools.
    ///
    /// On Windows a batch file (`.cmd`, `.bat`) is never started: it would run through
    /// `cmd.exe`, which re-parses the arguments (paths could inject commands).
    ///
    /// # Errors
    ///
    /// `NotFound` when no candidate exists on this machine, `Unsupported` when the only
    /// candidates were batch files, the errors of [`resolve`](Self::resolve), `Cancelled`, or
    /// the launcher's `Io` error.
    pub async fn launch(
        &self,
        kind: ToolKind,
        ctx: &LaunchContext,
        opts: &CallOptions,
    ) -> Result<LaunchResult> {
        let candidates = self.candidates(kind, ctx, opts).await?;
        let platform = self.d.env.platform();
        let mut skipped_batch = false;
        for c in &candidates {
            opts.cancel.check()?;
            let command = c.build(ctx)?;
            if platform == gitaverse_ports::Platform::Win32 && is_batch_file(&command.executable) {
                skipped_batch = true;
                continue;
            }
            if is_absolute_path(platform, &command.executable)
                && !self
                    .d
                    .fs
                    .exists(Path::new(&command.executable), &CallOptions::default())
                    .await
            {
                continue;
            }
            let request = LaunchRequest {
                executable: PathBuf::from(&command.executable),
                args: command.args.clone(),
                cwd: command.cwd.as_ref().map(PathBuf::from),
            };
            match self.d.launcher.launch(&request, opts) {
                Ok(tool) => {
                    return Ok(LaunchResult {
                        pid: tool.pid,
                        exit: tool.exit,
                        kind,
                        preset: c.preset.clone(),
                        command,
                    });
                }
                Err(e) if e.code() != ErrorCode::NotFound => return Err(e),
                Err(_) => {}
            }
        }
        if skipped_batch {
            return Err(fail(
                ErrorCode::Unsupported,
                Message::new(
                    "error.settings.tool-batch-file",
                    "The {kind} tool is a batch file (.cmd or .bat), which cannot be started safely; choose its .exe instead.",
                )
                .with_param("kind", kind.as_str()),
            ));
        }
        Err(fail(
            ErrorCode::NotFound,
            Message::new(
                "error.settings.tool-not-found",
                "No program was found for the {kind} tool.",
            )
            .with_param("kind", kind.as_str()),
        ))
    }

    async fn candidates(
        &self,
        kind: ToolKind,
        ctx: &LaunchContext,
        opts: &CallOptions,
    ) -> Result<Vec<Candidate>> {
        let read = SettingsReadOptions {
            repo: ctx.repo.clone(),
        };
        let selection = self.d.settings.get(kind.setting(), &read);
        let from_templates = |preset: &str, templates: &[&str]| -> Vec<Candidate> {
            templates
                .iter()
                .map(|t| Candidate {
                    preset: preset.to_owned(),
                    source: Source::Template((*t).to_owned()),
                })
                .collect()
        };
        match selection.preset.as_str() {
            "custom" => Ok(selection
                .template
                .as_deref()
                .map_or_else(Vec::new, |t| from_templates("custom", &[t]))),
            "auto" => match kind {
                ToolKind::Diff | ToolKind::Merge => Err(fail(
                    ErrorCode::Unsupported,
                    Message::new(
                        "error.settings.tool-use-git",
                        "The {kind} tool is not configured here; use the tool configured in git.",
                    )
                    .with_param("kind", kind.as_str()),
                )),
                ToolKind::Editor => self.auto_editor(opts).await,
                ToolKind::Terminal | ToolKind::FileManager => {
                    let preset = default_preset_id(kind).and_then(|id| find_preset(kind, id));
                    match preset {
                        Some(p) => self.platform_candidates(p, &from_templates),
                        None => Err(unknown_preset(kind, "auto")),
                    }
                }
            },
            id => match find_preset(kind, id) {
                Some(p) => self.platform_candidates(p, &from_templates),
                None => Err(unknown_preset(kind, id)),
            },
        }
    }

    fn platform_candidates(
        &self,
        preset: &ToolPreset,
        from_templates: &dyn Fn(&str, &[&str]) -> Vec<Candidate>,
    ) -> Result<Vec<Candidate>> {
        let templates = preset.commands_for(self.d.env.platform());
        if templates.is_empty() {
            return Err(fail(
                ErrorCode::Unsupported,
                Message::new(
                    "error.settings.tool-platform",
                    "{name} is not available on this platform.",
                )
                .with_param("name", preset.name),
            ));
        }
        Ok(from_templates(preset.id, templates))
    }

    async fn auto_editor(&self, opts: &CallOptions) -> Result<Vec<Candidate>> {
        let Some(editors) = &self.d.editors else {
            return Err(invalid(Message::new(
                "error.settings.editor-detector",
                "Editor detection is not available.",
            )));
        };
        let found = editors.detect(opts).await?;
        if found.is_empty() {
            return Err(fail(
                ErrorCode::NotFound,
                Message::new(
                    "error.settings.editor-none",
                    "No code editor was found; choose one in the settings.",
                ),
            ));
        }
        Ok(found
            .into_iter()
            .map(|e| Candidate {
                preset: e.id,
                source: Source::Parsed(ParsedTemplate {
                    executable: e.executable,
                    args: e.args,
                }),
            })
            .collect())
    }
}

#[cfg(test)]
#[path = "external_tools_tests.rs"]
mod tests;
