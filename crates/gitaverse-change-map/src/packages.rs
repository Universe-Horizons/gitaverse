//! Packages: the crate, package or app a changed path belongs to (the first level of the
//! changed-files tree).

/// The directories whose children are packages.
const PACKAGE_ROOTS: [&str; 5] = ["crates", "packages", "apps", "libs", "cmd"];

/// A package: its name and the directory it lives in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Package<'a> {
    /// The package directory's name (`gitaverse-ui-model`).
    pub name: &'a str,
    /// The package directory (`crates/gitaverse-ui-model`).
    pub root: &'a str,
}

/// The package of `path`: `crates/<name>/…`, `packages/<name>/…`, `apps/<name>/…`,
/// `libs/<name>/…` or `cmd/<name>/…`; `None` for any other path (and for a file directly in one
/// of those directories).
pub fn package_of(path: &str) -> Option<Package<'_>> {
    let (top, rest) = path.split_once('/')?;
    if !PACKAGE_ROOTS.contains(&top) {
        return None;
    }
    let (name, inner) = rest.split_once('/')?;
    if name.is_empty() || inner.is_empty() {
        return None;
    }
    Some(Package {
        name,
        root: &path[..top.len() + 1 + name.len()],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packages_are_the_children_of_the_package_roots() {
        assert_eq!(
            package_of("crates/gitaverse-ui-model/src/lib.rs"),
            Some(Package {
                name: "gitaverse-ui-model",
                root: "crates/gitaverse-ui-model"
            })
        );
        assert_eq!(package_of("packages/web/index.ts").unwrap().name, "web");
        assert_eq!(package_of("apps/desktop/main.ts").unwrap().name, "desktop");
        assert_eq!(package_of("libs/x/y/z.go").unwrap().root, "libs/x");
        assert_eq!(package_of("cmd/tool/main.go").unwrap().name, "tool");
        assert_eq!(package_of("crates/README.md"), None);
        assert_eq!(package_of("crates/x/"), None);
        assert_eq!(package_of("src/lib.rs"), None);
        assert_eq!(package_of("Cargo.toml"), None);
        assert_eq!(package_of("crates//x"), None);
    }
}
