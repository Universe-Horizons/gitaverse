//! Where a bundle lives: `<root>/<platform>-<arch>/{bin/git | cmd/git.exe}`. Pure path logic,
//! independent of the host (the Windows rules run and are tested on every host). Port of
//! `resolveBundledGit`, `bundleDirName` and `bundleRootEnvVar` in `bundled-git.ts`.

use gitaverse_git_exec::PathApi;
use gitaverse_ports::Platform;

/// Environment variable naming the bundle root when no `bundle_root` option is given (TS
/// `bundleRootEnvVar`).
pub const BUNDLE_ROOT_ENV_VAR: &str = "GITAVERSE_BUNDLED_GIT";

/// Files of one bundle, all absolute.
///
/// A bundle must be a relocatable build (`RUNTIME_PREFIX`, as Git for Windows and
/// dugite-native ship): it finds `libexec/git-core` and its templates relative to the
/// executable, because `GIT_EXEC_PATH` / `GIT_TEMPLATE_DIR` never reach a git child (the
/// command builder's environment allowlist strips them, ADR-0002 amendment).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BundleLayout {
    /// `<root>/<platform>-<arch>`.
    pub dir: String,
    /// `<dir>/bin/git`, or `<dir>\cmd\git.exe` on Windows.
    pub executable: String,
}

/// Node's `process.platform` name of `platform` (`linux`, `darwin`, `win32`).
pub fn platform_name(platform: Platform) -> &'static str {
    match platform {
        Platform::Linux => "linux",
        Platform::Darwin => "darwin",
        Platform::Win32 => "win32",
    }
}

/// `<platform>-<arch>` directory name of a bundle (TS `bundleDirName`).
pub fn bundle_dir_name(platform: Platform, arch: &str) -> String {
    format!("{}-{arch}", platform_name(platform))
}

/// The architecture of this build under Node's `process.arch` names (`x64`, `arm64`, `ia32`,
/// ...), the default architecture of a bundle. Architectures Node does not name keep Rust's
/// `std::env::consts::ARCH` spelling.
pub fn host_arch() -> &'static str {
    node_arch(std::env::consts::ARCH, cfg!(target_endian = "little"))
}

/// Maps a Rust architecture name to Node's `process.arch` name.
pub(crate) fn node_arch(rust_arch: &'static str, little_endian: bool) -> &'static str {
    match rust_arch {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        "loongarch64" => "loong64",
        "powerpc" => "ppc",
        "powerpc64" => "ppc64",
        "mips" if little_endian => "mipsel",
        other => other,
    }
}

/// `^[A-Za-z0-9_]+$`: the architecture becomes a path segment, so it must be a plain
/// identifier.
fn is_plain_identifier(arch: &str) -> bool {
    !arch.is_empty() && arch.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// `^(?:[A-Za-z]:[\\/]|\\\\)`: a drive root or a UNC prefix.
fn is_windows_root(root: &str) -> bool {
    let b = root.as_bytes();
    match b {
        [letter, b':', sep, ..] => letter.is_ascii_alphabetic() && matches!(sep, b'\\' | b'/'),
        [b'\\', b'\\', ..] => true,
        _ => false,
    }
}

fn is_win_sep(c: char) -> bool {
    c == '\\' || c == '/'
}

/// Node's `path.win32.join` for a UNC first part (`\\server\share\...`): the `\\server\share`
/// device is kept and `..` does not climb above it. `None` when `first` is not a UNC path
/// (exactly two leading separators followed by a name), so the plain rules apply (Node also
/// collapses three or more leading separators into one).
fn join_unc(parts: &[&str]) -> Option<String> {
    let first = parts.first()?;
    let mut chars = first.chars();
    let (Some(a), Some(b), Some(c)) = (chars.next(), chars.next(), chars.next()) else {
        return None;
    };
    if !(is_win_sep(a) && is_win_sep(b)) || is_win_sep(c) {
        return None;
    }
    let mut segments = parts
        .iter()
        .flat_map(|p| p.split(is_win_sep))
        .filter(|s| !s.is_empty());
    let server = segments.next()?;
    let mut device = format!("\\\\{server}");
    if let Some(share) = segments.next() {
        device.push('\\');
        device.push_str(share);
    }
    let mut tail: Vec<&str> = Vec::new();
    for s in segments {
        match s {
            "." => {}
            ".." => {
                tail.pop();
            }
            s => tail.push(s),
        }
    }
    device.push('\\');
    device.push_str(&tail.join("\\"));
    Some(device)
}

/// `path.join` of `platform`.
fn join(platform: Platform, parts: &[&str]) -> String {
    if platform == Platform::Win32
        && let Some(unc) = join_unc(parts)
    {
        return unc;
    }
    PathApi::of(platform).join(parts)
}

/// Resolves the paths of the bundle for a platform and architecture. Pure.
///
/// Returns `None` when `root` is empty or not absolute for the platform (on Windows it must
/// start with a drive root `C:\` / `C:/` or a UNC prefix `\\`), or when `arch` is not a plain
/// identifier (`^[A-Za-z0-9_]+$`), because it becomes a path segment.
pub fn resolve_bundled_git(platform: Platform, arch: &str, root: &str) -> Option<BundleLayout> {
    let absolute = match platform {
        Platform::Win32 => is_windows_root(root),
        Platform::Linux | Platform::Darwin => root.starts_with('/'),
    };
    if !absolute || !is_plain_identifier(arch) {
        return None;
    }
    let dir = join(platform, &[root, &bundle_dir_name(platform, arch)]);
    let executable = match platform {
        Platform::Win32 => join(platform, &[&dir, "cmd", "git.exe"]),
        Platform::Linux | Platform::Darwin => join(platform, &[&dir, "bin", "git"]),
    };
    Some(BundleLayout { dir, executable })
}
