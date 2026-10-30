//! The GPU environment of the window (ADR-0006, notes on decision 6, "Drivers"): before GPUI
//! starts, the binary runs itself once more with only the Vulkan drivers of the machine's own
//! GPUs selected and libglvnd's EGL vendors hidden.
//!
//! GPUI 0.3.9 creates its wgpu instance with `Backends::VULKAN | Backends::GL`. The Vulkan
//! loader then loads every installed driver (lavapipe and its LLVM among them), and the GL
//! backend loads every vendor's EGL (Mesa's gallium and LLVM, NVIDIA's EGL and GL), although
//! the window renders with one Vulkan device. Both read their driver lists from the
//! environment, which a running process cannot change without `unsafe` (edition 2024); a
//! process started with [`std::os::unix::process::CommandExt::exec`] can, and keeps its PID.
//!
//! - [`relaunch_narrowed`]: at start-up, when [`plan`] finds something to narrow, it execs the
//!   binary with [`VK_SELECT`] and [`EGL_VENDORS`] set and [`REEXEC_ENV`] `=1`.
//! - [`relaunch_fallback`]: when the narrowed process could not open its window, it execs the
//!   binary with the inherited environment and [`REEXEC_ENV`] `=fallback`.
//!
//! The narrowed process also gets [`MALLOC_ARENA_ENV`] `=` [`MALLOC_ARENAS`] when the user set
//! neither it nor `GLIBC_TUNABLES`: glibc gives each thread that allocates its own arena (up to
//! eight per core), and the free memory each arena keeps after a repository closes added up to
//! most of the memory a close/open cycle seemed to retain (testing.md, "Memory scenarios").
//!
//! Children of the app never see these variables: `gitaverse_adapter_os::ProcessFacts::live`
//! drops them (`relaunch_only_env`), and the terminal launcher removes them.
//! `GITAVERSE_NO_REEXEC=1` turns the re-exec off.

use std::ffi::OsString;
use std::path::Path;

pub use gitaverse_adapter_os::{
    MALLOC_ARENA_ENV, RELAUNCH_ADDED_ENV, RELAUNCH_ENV as REEXEC_ENV, RELAUNCH_MALLOC_ENV,
    relaunch_only_env,
};

/// The Vulkan loader's driver selection (globs over the manifest file names).
pub const VK_SELECT: &str = "VK_LOADER_DRIVERS_SELECT";
/// libglvnd's EGL vendor list; a file that does not exist hides every vendor, so wgpu's GL
/// backend finds no display and only Vulkan is enumerated. Never NVIDIA's own manifest:
/// khronos-egl panics on it.
pub const EGL_VENDORS: &str = "__EGL_VENDOR_LIBRARY_FILENAMES";
/// The value of [`EGL_VENDORS`]: a path that does not exist.
const NO_EGL_VENDOR: &str = "/nonexistent/gitaverse-no-egl-vendor.json";
/// The malloc arenas of the narrowed process (glibc's default is eight per core).
pub const MALLOC_ARENAS: &str = "2";
/// glibc's tunables; a user who sets them chose the allocator's settings.
const GLIBC_TUNABLES: &str = "GLIBC_TUNABLES";
/// The user's opt-out.
pub const NO_REEXEC_ENV: &str = "GITAVERSE_NO_REEXEC";
/// [`REEXEC_ENV`] of the narrowed process.
const NARROWED: &str = "1";
/// [`REEXEC_ENV`] of the fallback process.
const FALLBACK: &str = "fallback";

/// Variables that mean the user (or a sandbox, or an offload setup) chose the drivers: when one
/// is set, nothing is narrowed. Names ending in `_` are prefixes.
const USER_CHOICE: &[&str] = &[
    "VK_DRIVER_FILES",
    "VK_ICD_FILENAMES",
    "VK_ADD_DRIVER_FILES",
    "VK_LOADER_DRIVERS_",
    "__EGL_VENDOR_",
    "__GLX_VENDOR_LIBRARY_NAME",
    "__NV_PRIME_RENDER_OFFLOAD",
    "DRI_PRIME",
    "MESA_VK_DEVICE_SELECT",
    "LIBGL_ALWAYS_SOFTWARE",
    "WGPU_",
    // Flatpak, AppImage and Snap see other manifest directories (the runtime's, /run/host).
    "FLATPAK_ID",
    "APPIMAGE",
    "SNAP",
    NO_REEXEC_ENV,
    REEXEC_ENV,
];

/// The PCI vendors whose Vulkan drivers are selected, and the words of their manifest names
/// (`nvidia_icd.json`, Mesa's `nouveau_icd`, `radeon_icd`, AMDVLK's `amd_icd64`, `intel_icd`,
/// `intel_hasvk_icd`).
const VENDORS: &[(&str, &[&str])] = &[
    ("0x10de", &["nvidia", "nouveau"]),
    ("0x1002", &["radeon", "amd"]),
    ("0x8086", &["intel"]),
];

/// Where the system's Vulkan driver manifests are installed.
pub const ICD_DIRS: &[&str] = &[
    "/usr/share/vulkan/icd.d",
    "/usr/local/share/vulkan/icd.d",
    "/etc/vulkan/icd.d",
];
/// The DRM devices of the kernel.
pub const DRM_DIR: &str = "/sys/class/drm";

/// The variables the narrowed process gets, or `None` when the environment is left alone:
/// not Linux, a variable of [`USER_CHOICE`] is set (`names` are the environment's names), a
/// GPU of an unknown vendor is present, no GPU is found, or no manifest of the found vendors is
/// installed (`manifests` are file names). Hybrid machines select every vendor found. The
/// malloc arena cap is added unless the user set [`MALLOC_ARENA_ENV`] or `GLIBC_TUNABLES`.
pub fn plan(
    linux: bool,
    names: &[String],
    vendors: &[String],
    manifests: &[String],
) -> Option<Vec<(&'static str, String)>> {
    let chosen = names.iter().any(|name| {
        USER_CHOICE.iter().any(|c| {
            if c.ends_with('_') {
                name.starts_with(c)
            } else {
                name == c
            }
        })
    });
    if !linux || chosen || vendors.is_empty() {
        return None;
    }
    let mut words: Vec<&str> = Vec::new();
    for vendor in vendors {
        let (_, known) = VENDORS
            .iter()
            .find(|(id, _)| vendor.trim().eq_ignore_ascii_case(id))?;
        for word in *known {
            if !words.contains(word) {
                words.push(word);
            }
        }
    }
    let installed = manifests.iter().any(|m| {
        let m = m.to_ascii_lowercase();
        words.iter().any(|w| m.contains(w))
    });
    if !installed {
        return None;
    }
    let globs: Vec<String> = words.iter().map(|w| format!("*{w}*")).collect();
    let mut vars = vec![
        (VK_SELECT, globs.join(",")),
        (EGL_VENDORS, NO_EGL_VENDOR.to_owned()),
        (REEXEC_ENV, NARROWED.to_owned()),
    ];
    if !names
        .iter()
        .any(|n| n == MALLOC_ARENA_ENV || n == GLIBC_TUNABLES)
    {
        vars.push((MALLOC_ARENA_ENV, MALLOC_ARENAS.to_owned()));
        vars.push((RELAUNCH_MALLOC_ENV, NARROWED.to_owned()));
    }
    Some(vars)
}

/// The PCI vendor ids (`0x10de`) of the DRM cards under `drm` (`card0`, `card1`, not their
/// connectors); cards without a PCI vendor (platform devices) are left out.
pub fn read_vendors(drm: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(drm) else {
        return Vec::new();
    };
    let mut vendors: Vec<String> = entries
        .filter_map(|e| {
            let name = e.ok()?.file_name().into_string().ok()?;
            let n = name.strip_prefix("card")?;
            if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let id = std::fs::read_to_string(drm.join(&name).join("device/vendor")).ok()?;
            Some(id.trim().to_ascii_lowercase())
        })
        .collect();
    vendors.sort();
    vendors.dedup();
    vendors
}

/// The `.json` file names in `dirs`.
pub fn read_manifests(dirs: &[&Path]) -> Vec<String> {
    dirs.iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| {
            Path::new(n)
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        })
        .collect()
}

/// The binary again with the same arguments (and `argv[0]`).
#[cfg(unix)]
fn same_command() -> Option<std::process::Command> {
    use std::os::unix::process::CommandExt as _;
    let exe = std::env::current_exe().ok()?;
    let mut args = std::env::args_os();
    let arg0 = args.next().unwrap_or_else(|| OsString::from(&exe));
    let mut cmd = std::process::Command::new(exe);
    cmd.arg0(arg0).args(args);
    Some(cmd)
}

/// Execs the binary with the narrowed driver set when [`plan`] has one; returns (and the app
/// starts in this process) when it has none or the exec fails.
#[cfg(unix)]
pub fn relaunch_narrowed() {
    use std::os::unix::process::CommandExt as _;
    let names: Vec<String> = std::env::vars_os()
        .filter_map(|(k, _)| k.into_string().ok())
        .collect();
    let dirs: Vec<&Path> = ICD_DIRS.iter().map(Path::new).collect();
    let Some(vars) = plan(
        cfg!(target_os = "linux"),
        &names,
        &read_vendors(Path::new(DRM_DIR)),
        &read_manifests(&dirs),
    ) else {
        return;
    };
    if let Some(mut cmd) = same_command() {
        // Only returns on failure.
        let _ = cmd.envs(vars).exec();
    }
}

/// Whether this process is the narrowed one (`env` reads the environment).
pub fn is_narrowed(env: &dyn Fn(&str) -> Option<String>) -> bool {
    env(REEXEC_ENV).as_deref() == Some(NARROWED)
}

/// After the narrowed process could not open its window: execs the binary with the inherited
/// environment (the narrowing variables removed) and [`REEXEC_ENV`] `=fallback`. Returns
/// when this is not the narrowed process or the exec fails.
#[cfg(unix)]
pub fn relaunch_fallback(env: &dyn Fn(&str) -> Option<String>) {
    use std::os::unix::process::CommandExt as _;
    if !is_narrowed(env) {
        return;
    }
    if let Some(mut cmd) = same_command() {
        for key in RELAUNCH_ADDED_ENV {
            cmd.env_remove(key);
        }
        let _ = cmd.env(REEXEC_ENV, FALLBACK).exec();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| (*x).to_owned()).collect()
    }

    const ALL: &[&str] = &[
        "intel_icd.json",
        "intel_hasvk_icd.json",
        "lvp_icd.json",
        "nouveau_icd.json",
        "nvidia_icd.json",
        "radeon_icd.x86_64.json",
        "virtio_icd.json",
    ];

    fn globs(plan: Option<Vec<(&'static str, String)>>) -> Option<String> {
        let vars = plan?;
        assert!(vars.contains(&(EGL_VENDORS, NO_EGL_VENDOR.to_owned())));
        assert!(vars.contains(&(REEXEC_ENV, "1".to_owned())));
        vars.into_iter()
            .find(|(k, _)| *k == VK_SELECT)
            .map(|(_, v)| v)
    }

    #[test]
    fn each_vendor_selects_its_own_drivers() {
        let path = s(&["PATH", "HOME"]);
        let p = |v: &[&str]| globs(plan(true, &path, &s(v), &s(ALL)));
        assert_eq!(p(&["0x10de"]).as_deref(), Some("*nvidia*,*nouveau*"));
        assert_eq!(p(&["0x1002\n"]).as_deref(), Some("*radeon*,*amd*"));
        assert_eq!(p(&["0x8086"]).as_deref(), Some("*intel*"));
        // A hybrid laptop keeps both.
        assert_eq!(
            p(&["0x8086", "0x10DE"]).as_deref(),
            Some("*intel*,*nvidia*,*nouveau*")
        );
    }

    #[test]
    fn nothing_is_narrowed_on_an_unknown_or_missing_gpu_or_driver() {
        let path = s(&["PATH"]);
        // No GPU, a virtual GPU, or a known one next to a virtual one.
        assert_eq!(plan(true, &path, &[], &s(ALL)), None);
        assert_eq!(plan(true, &path, &s(&["0x1af4"]), &s(ALL)), None);
        assert_eq!(plan(true, &path, &s(&["0x10de", "0x15ad"]), &s(ALL)), None);
        // An NVIDIA card with only Mesa's software and Intel drivers installed.
        let other = s(&["lvp_icd.json", "intel_icd.json"]);
        assert_eq!(plan(true, &path, &s(&["0x10de"]), &other), None);
        // Not Linux.
        assert_eq!(plan(false, &path, &s(&["0x10de"]), &s(ALL)), None);
    }

    #[test]
    fn the_users_own_choice_is_respected() {
        for name in [
            "VK_DRIVER_FILES",
            "VK_ICD_FILENAMES",
            "VK_LOADER_DRIVERS_DISABLE",
            "VK_LOADER_DRIVERS_SELECT",
            "__EGL_VENDOR_LIBRARY_DIRS",
            "WGPU_BACKEND",
            "DRI_PRIME",
            "__NV_PRIME_RENDER_OFFLOAD",
            "FLATPAK_ID",
            "APPIMAGE",
            "SNAP",
            "GITAVERSE_NO_REEXEC",
            // Already re-executed (narrowed or fallback): never again.
            "GITAVERSE_REEXEC",
        ] {
            let names = s(&["PATH", name]);
            assert_eq!(plan(true, &names, &s(&["0x10de"]), &s(ALL)), None, "{name}");
        }
        // Look-alikes are not a choice.
        let names = s(&["SNAPSHOT", "VK_LAYER_PATH"]);
        assert!(plan(true, &names, &s(&["0x10de"]), &s(ALL)).is_some());
    }

    #[test]
    fn the_narrowed_process_caps_the_malloc_arenas_unless_the_user_set_them() {
        let arenas = |names: &[&str]| {
            plan(true, &s(names), &s(&["0x8086"]), &s(ALL))
                .unwrap()
                .into_iter()
                .filter(|(k, _)| *k == MALLOC_ARENA_ENV || *k == RELAUNCH_MALLOC_ENV)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            arenas(&["PATH"]),
            [
                (MALLOC_ARENA_ENV, "2".to_owned()),
                (RELAUNCH_MALLOC_ENV, "1".to_owned())
            ]
        );
        assert_eq!(arenas(&["PATH", "MALLOC_ARENA_MAX"]), []);
        assert_eq!(arenas(&["GLIBC_TUNABLES"]), []);
        // A look-alike is not the user's setting.
        assert_eq!(arenas(&["MALLOC_ARENA_TEST"]).len(), 2);
    }

    #[test]
    fn the_fallback_runs_only_in_the_narrowed_process() {
        assert!(is_narrowed(&|k| (k == REEXEC_ENV).then(|| "1".to_owned())));
        assert!(!is_narrowed(
            &|k| (k == REEXEC_ENV).then(|| "fallback".to_owned())
        ));
        assert!(!is_narrowed(&|_| None));
    }

    #[test]
    fn the_cards_and_manifests_are_read_from_their_directories() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let drm = root.join("drm");
        for (card, vendor) in [
            ("card0", Some("0x8086\n")),
            ("card1", Some("0x10DE\n")),
            ("card1-DP-1", Some("0x1af4\n")),
            ("card2", None),
            ("renderD128", Some("0x1af4\n")),
        ] {
            let device = drm.join(card).join("device");
            std::fs::create_dir_all(&device).unwrap();
            if let Some(v) = vendor {
                std::fs::write(device.join("vendor"), v).unwrap();
            }
        }
        assert_eq!(read_vendors(&drm), s(&["0x10de", "0x8086"]));
        assert_eq!(read_vendors(&root.join("missing")), Vec::<String>::new());

        let icd = root.join("icd.d");
        std::fs::create_dir_all(&icd).unwrap();
        for f in ["nvidia_icd.json", "README"] {
            std::fs::write(icd.join(f), "{}").unwrap();
        }
        let missing = root.join("none");
        assert_eq!(
            read_manifests(&[icd.as_path(), missing.as_path()]),
            s(&["nvidia_icd.json"])
        );
    }
}
