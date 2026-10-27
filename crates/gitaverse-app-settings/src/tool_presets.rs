//! Built-in external tool presets (Strategy pattern: one strategy per platform). Each preset
//! lists command templates in order of preference; a launch tries them until a program starts.
//! Port of `settings/tool-presets.ts`.

use gitaverse_ports::Platform;

use crate::model::ToolKind;

/// Command templates of one platform.
pub type PlatformCommands = (Platform, &'static [&'static str]);

/// One external tool the user can pick (TS `ToolPreset`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolPreset {
    /// Preset id (`meld`).
    pub id: &'static str,
    /// Display name.
    pub name: &'static str,
    /// The tool kind.
    pub kind: ToolKind,
    /// Command templates per platform, best first. A program that is an absolute path is only
    /// tried when it exists; a bare name is looked up on `PATH` by the process spawner.
    pub commands: &'static [PlatformCommands],
}

impl ToolPreset {
    /// The templates of `platform` (empty when the tool does not exist there).
    pub fn commands_for(&self, platform: Platform) -> &'static [&'static str] {
        self.commands
            .iter()
            .find(|(p, _)| *p == platform)
            .map_or(&[], |(_, c)| c)
    }
}

/// The same templates on every platform.
macro_rules! all {
    ($($c:expr),+ $(,)?) => {
        &[
            (Platform::Linux, &[$($c),+]),
            (Platform::Darwin, &[$($c),+]),
            (Platform::Win32, &[$($c),+]),
        ]
    };
}

const fn preset(
    id: &'static str,
    name: &'static str,
    kind: ToolKind,
    commands: &'static [PlatformCommands],
) -> ToolPreset {
    ToolPreset {
        id,
        name,
        kind,
        commands,
    }
}

use Platform::{Darwin, Linux, Win32};
use ToolKind::{Diff, Editor, FileManager, Merge, Terminal};

/// The built-in presets (F-036, F-097, F-137, F-143), TS `toolPresets`.
pub const TOOL_PRESETS: [ToolPreset; 26] = [
    preset(
        "beyond-compare",
        "Beyond Compare",
        Diff,
        &[
            (Linux, &["bcompare \"{local}\" \"{remote}\""]),
            (
                Darwin,
                &[
                    "bcomp \"{local}\" \"{remote}\"",
                    "bcompare \"{local}\" \"{remote}\"",
                ],
            ),
            (
                Win32,
                &[
                    "\"C:\\Program Files\\Beyond Compare 4\\BCompare.exe\" \"{local}\" \"{remote}\"",
                    "BCompare.exe \"{local}\" \"{remote}\"",
                ],
            ),
        ],
    ),
    preset(
        "kaleidoscope",
        "Kaleidoscope",
        Diff,
        &[(Darwin, &["ksdiff \"{local}\" \"{remote}\""])],
    ),
    preset(
        "p4merge",
        "P4Merge",
        Diff,
        all!("p4merge \"{local}\" \"{remote}\""),
    ),
    preset(
        "araxis",
        "Araxis Merge",
        Diff,
        &[
            (Linux, &["araxis \"{local}\" \"{remote}\""]),
            (
                Darwin,
                &[
                    "araxisgitdiff \"{local}\" \"{remote}\"",
                    "compare \"{local}\" \"{remote}\"",
                ],
            ),
            (Win32, &["compare.exe \"{local}\" \"{remote}\""]),
        ],
    ),
    preset(
        "kdiff3",
        "KDiff3",
        Diff,
        all!("kdiff3 \"{local}\" \"{remote}\""),
    ),
    preset("meld", "Meld", Diff, all!("meld \"{local}\" \"{remote}\"")),
    preset(
        "vscode",
        "Visual Studio Code",
        Diff,
        all!("code --wait --diff \"{local}\" \"{remote}\""),
    ),
    preset(
        "beyond-compare",
        "Beyond Compare",
        Merge,
        &[
            (
                Linux,
                &["bcompare \"{local}\" \"{remote}\" \"{base}\" \"{merged}\""],
            ),
            (
                Darwin,
                &["bcomp \"{local}\" \"{remote}\" \"{base}\" \"{merged}\""],
            ),
            (
                Win32,
                &[
                    "\"C:\\Program Files\\Beyond Compare 4\\BCompare.exe\" \"{local}\" \"{remote}\" \"{base}\" \"{merged}\"",
                    "BCompare.exe \"{local}\" \"{remote}\" \"{base}\" \"{merged}\"",
                ],
            ),
        ],
    ),
    preset(
        "p4merge",
        "P4Merge",
        Merge,
        all!("p4merge \"{base}\" \"{local}\" \"{remote}\" \"{merged}\""),
    ),
    preset(
        "araxis",
        "Araxis Merge",
        Merge,
        &[
            (
                Linux,
                &["araxis -wait -merge -3 -a1 \"{base}\" \"{local}\" \"{remote}\" \"{merged}\""],
            ),
            (
                Darwin,
                &["araxisgitmerge \"{remote}\" \"{base}\" \"{local}\" \"{merged}\""],
            ),
            (
                Win32,
                &[
                    "compare.exe -wait -merge -3 -a1 \"{base}\" \"{local}\" \"{remote}\" \"{merged}\"",
                ],
            ),
        ],
    ),
    preset(
        "kdiff3",
        "KDiff3",
        Merge,
        all!("kdiff3 \"{base}\" \"{local}\" \"{remote}\" -o \"{merged}\""),
    ),
    preset(
        "meld",
        "Meld",
        Merge,
        all!("meld \"{local}\" \"{base}\" \"{remote}\" --output \"{merged}\""),
    ),
    preset(
        "vscode",
        "Visual Studio Code",
        Merge,
        all!("code --wait --merge \"{remote}\" \"{local}\" \"{base}\" \"{merged}\""),
    ),
    preset(
        "vscode",
        "Visual Studio Code",
        Editor,
        all!("code --goto \"{file}:{line}\""),
    ),
    preset(
        "vscode-insiders",
        "VS Code Insiders",
        Editor,
        all!("code-insiders --goto \"{file}:{line}\""),
    ),
    preset(
        "vscodium",
        "VSCodium",
        Editor,
        all!("codium --goto \"{file}:{line}\""),
    ),
    preset(
        "sublime",
        "Sublime Text",
        Editor,
        &[
            (Linux, &["subl \"{file}:{line}\""]),
            (Darwin, &["subl \"{file}:{line}\""]),
            (
                Win32,
                &[
                    "\"C:\\Program Files\\Sublime Text\\subl.exe\" \"{file}:{line}\"",
                    "subl.exe \"{file}:{line}\"",
                ],
            ),
        ],
    ),
    preset(
        "intellij",
        "IntelliJ IDEA",
        Editor,
        all!("idea --line {line} \"{file}\""),
    ),
    preset(
        "webstorm",
        "WebStorm",
        Editor,
        all!("webstorm --line {line} \"{file}\""),
    ),
    preset("zed", "Zed", Editor, all!("zed \"{file}:{line}\"")),
    preset(
        "notepad-plus-plus",
        "Notepad++",
        Editor,
        &[(
            Win32,
            &[
                "\"C:\\Program Files\\Notepad++\\notepad++.exe\" -n{line} \"{file}\"",
                "notepad++.exe -n{line} \"{file}\"",
            ],
        )],
    ),
    preset(
        "textmate",
        "TextMate",
        Editor,
        &[(Darwin, &["mate --line {line} \"{file}\""])],
    ),
    preset(
        "kate",
        "Kate",
        Editor,
        &[(Linux, &["kate --line {line} \"{file}\""])],
    ),
    preset(
        "gedit",
        "gedit",
        Editor,
        &[(Linux, &["gedit +{line} \"{file}\""])],
    ),
    preset(
        "default-terminal",
        "System terminal",
        Terminal,
        &[
            (
                Linux,
                &[
                    "x-terminal-emulator",
                    "gnome-terminal --working-directory=\"{repo}\"",
                    "konsole --workdir \"{repo}\"",
                    "xfce4-terminal --working-directory=\"{repo}\"",
                    "xterm",
                ],
            ),
            (Darwin, &["open -a Terminal \"{repo}\""]),
            (Win32, &["wt.exe -d \"{repo}\"", "powershell.exe -NoExit"]),
        ],
    ),
    preset(
        "default-file-manager",
        "System file manager",
        FileManager,
        &[
            (Linux, &["xdg-open \"{repo}\"", "gio open \"{repo}\""]),
            (Darwin, &["open \"{repo}\""]),
            (Win32, &["explorer.exe \"{repo}\""]),
        ],
    ),
];

fn tool_presets() -> impl Iterator<Item = &'static ToolPreset> {
    TOOL_PRESETS.iter()
}

/// Presets of `kind` that exist on `platform`.
pub fn presets_for(kind: ToolKind, platform: Platform) -> Vec<&'static ToolPreset> {
    tool_presets()
        .filter(|p| p.kind == kind && !p.commands_for(platform).is_empty())
        .collect()
}

/// The preset with `id` for `kind`, if any.
pub fn find_preset(kind: ToolKind, id: &str) -> Option<&'static ToolPreset> {
    tool_presets().find(|p| p.kind == kind && p.id == id)
}

/// The preset `auto` resolves to for `terminal` and `fileManager`.
pub fn default_preset_id(kind: ToolKind) -> Option<&'static str> {
    match kind {
        Terminal => Some("default-terminal"),
        FileManager => Some("default-file-manager"),
        Diff | Merge | Editor => None,
    }
}

#[cfg(test)]
#[path = "tool_presets_tests.rs"]
mod tests;
