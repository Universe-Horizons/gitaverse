//! `InitService` (F-028): creates a repository and writes the chosen templates (`.gitignore`
//! sets, a licence, a README). Template method: validate -> `git init` -> write each file.
//! Existing files are never overwritten (they are reported as skipped). Initialising is not a
//! journaled command: there is no repository (and so no session) before it. Port of
//! `local/init-service.ts`.

use std::fmt;
use std::path::Path;
use std::sync::Arc;

use gitaverse_domain::{RepoPath, RepoRelativePath, RepositoryInfo};
use gitaverse_kernel::{CallOptions, ErrorCode, Result};
use gitaverse_ports::{
    ClockPort, FileSystemPort, InitOptions as GitInitOptions, RepositoryDiscoveryPort,
};

use crate::init_templates::{INIT_TEMPLATES, render_gitignore, render_licence};
use crate::support::{js_trim, local_error, must};

/// Dependencies of [`InitService`].
#[derive(Clone)]
pub struct InitServiceDeps {
    /// Runs `git init` (any engine's discovery port).
    pub discovery: Arc<dyn RepositoryDiscoveryPort>,
    /// Writes the template files.
    pub fs: Arc<dyn FileSystemPort>,
    /// The licence year.
    pub clock: Arc<dyn ClockPort>,
}

impl fmt::Debug for InitServiceDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InitServiceDeps").finish_non_exhaustive()
    }
}

/// A licence by SPDX id, with the copyright line's values (TS `LicenceChoice`; TS also accepts
/// a bare id string, which is [`LicenceChoice::id`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LicenceChoice {
    /// The SPDX id (`MIT`).
    pub id: String,
    /// Default: `the authors`.
    pub holder: Option<String>,
    /// Default: the current year.
    pub year: Option<i64>,
}

impl LicenceChoice {
    /// The licence `id` with the default holder and year.
    pub fn id(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            holder: None,
            year: None,
        }
    }
}

impl From<&str> for LicenceChoice {
    fn from(id: &str) -> Self {
        Self::id(id)
    }
}

/// The README of a new repository (TS `readme?: boolean | string`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ReadmeChoice {
    /// No README (TS `false` or absent).
    #[default]
    None,
    /// A README titled with the directory name (TS `true`).
    DirectoryName,
    /// A README with this title (TS a string).
    Titled(String),
}

/// Options of [`InitService::init`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InitOptions {
    /// A bare repository (no files are written).
    pub bare: Option<bool>,
    /// The initial branch.
    pub initial_branch: Option<String>,
    /// `.gitignore` sets (names of the catalogue), concatenated in this order.
    pub gitignore_templates: Vec<String>,
    /// A licence.
    pub licence: Option<LicenceChoice>,
    /// The README.
    pub readme: ReadmeChoice,
}

/// What [`InitService::init`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitResult {
    /// The new repository.
    pub info: RepositoryInfo,
    /// Repository-relative files written.
    pub created: Vec<String>,
    /// Template files that already existed (left untouched).
    pub skipped: Vec<String>,
}

/// The names in the catalogue (TS `InitService.templates()`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateNames {
    /// The `.gitignore` sets.
    pub gitignore: Vec<String>,
    /// The licence ids.
    pub licences: Vec<String>,
}

/// The calendar year (UTC) of `ms` milliseconds since the epoch (no calendar library in
/// application code).
pub fn year_of(ms: i64) -> i64 {
    // Civil-from-days (Howard Hinnant), valid for the whole proleptic Gregorian calendar.
    let days = ms.div_euclid(86_400_000) + 719_468;
    let era = days.div_euclid(146_097);
    let doe = days - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    yoe + era * 400 + i64::from(month <= 2)
}

fn base_name(path: &str) -> &str {
    path.split(['\\', '/'])
        .rfind(|p| !p.is_empty())
        .unwrap_or(path)
}

struct PlannedFile {
    name: &'static str,
    content: String,
}

/// Creates repositories from the template catalogue.
pub struct InitService {
    deps: InitServiceDeps,
}

impl fmt::Debug for InitService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InitService").finish_non_exhaustive()
    }
}

impl InitService {
    /// A service over `deps`.
    pub fn new(deps: InitServiceDeps) -> Self {
        Self { deps }
    }

    /// The names in the catalogue.
    pub fn templates(&self) -> TemplateNames {
        TemplateNames {
            gitignore: INIT_TEMPLATES
                .gitignore()
                .iter()
                .map(|(n, _)| (*n).to_owned())
                .collect(),
            licences: INIT_TEMPLATES
                .licences()
                .iter()
                .map(|(n, _)| (*n).to_owned())
                .collect(),
        }
    }

    /// Initialises a repository at `path` (created when missing) and writes the templates into
    /// its worktree. A bare repository gets no files.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for an unknown template (checked before anything is created), the init
    /// or file system error otherwise.
    pub async fn init(
        &self,
        path: &str,
        opts: &InitOptions,
        o: &CallOptions,
    ) -> Result<InitResult> {
        let planned = self.plan(path, opts)?;
        let info = self
            .deps
            .discovery
            .init(
                Path::new(path),
                &GitInitOptions {
                    bare: opts.bare.unwrap_or(false),
                    initial_branch: opts.initial_branch.clone(),
                    object_format: None,
                },
                o,
            )
            .await?;
        let root = match &info.worktree {
            Some(root) if !info.is_bare => root.clone(),
            _ => {
                return Ok(InitResult {
                    info,
                    created: Vec::new(),
                    skipped: Vec::new(),
                });
            }
        };
        let mut created = Vec::new();
        let mut skipped = Vec::new();
        for f in &planned {
            if self.write_new(&root, f, o).await? {
                created.push(f.name.to_owned());
            } else {
                skipped.push(f.name.to_owned());
            }
        }
        Ok(InitResult {
            info,
            created,
            skipped,
        })
    }

    fn plan(&self, path: &str, opts: &InitOptions) -> Result<Vec<PlannedFile>> {
        let mut files = Vec::new();
        let sets = &opts.gitignore_templates;
        if let Some(unknown) = sets
            .iter()
            .find(|s| INIT_TEMPLATES.gitignore_text(s).is_none())
        {
            return Err(local_error(
                ErrorCode::InvalidArgument,
                "local.init.unknownGitignore",
                "Unknown .gitignore template.",
            )
            .with_detail("name", unknown.as_str()));
        }
        if !sets.is_empty() {
            let mut unique: Vec<&str> = Vec::new();
            for s in sets {
                if !unique.contains(&s.as_str()) {
                    unique.push(s);
                }
            }
            files.push(PlannedFile {
                name: ".gitignore",
                content: render_gitignore(&unique),
            });
        }
        if let Some(choice) = &opts.licence {
            let Some(text) = INIT_TEMPLATES.licence_text(&choice.id) else {
                return Err(local_error(
                    ErrorCode::InvalidArgument,
                    "local.init.unknownLicence",
                    "Unknown licence.",
                )
                .with_detail("id", choice.id.as_str()));
            };
            let holder = choice.holder.as_deref().map(js_trim).unwrap_or_default();
            let now_ms = i64::try_from(self.deps.clock.now().as_millis()).unwrap_or(i64::MAX);
            files.push(PlannedFile {
                name: "LICENSE",
                content: render_licence(
                    text,
                    choice.year.unwrap_or_else(|| year_of(now_ms)),
                    if holder.is_empty() {
                        "the authors"
                    } else {
                        holder
                    },
                ),
            });
        }
        let title = match &opts.readme {
            ReadmeChoice::None => None,
            ReadmeChoice::DirectoryName => Some(base_name(path).to_owned()),
            ReadmeChoice::Titled(t) => Some(t.clone()),
        };
        if let Some(title) = title {
            files.push(PlannedFile {
                name: "README.md",
                content: INIT_TEMPLATES.readme(&title),
            });
        }
        Ok(files)
    }

    /// Writes `f` unless it exists; `true` when written.
    async fn write_new(&self, root: &RepoPath, f: &PlannedFile, o: &CallOptions) -> Result<bool> {
        let target = root.join(&must(RepoRelativePath::parse(f.name))?);
        let path = Path::new(target.as_str());
        if self.deps.fs.stat(path, o).await?.is_some() {
            return Ok(false);
        }
        self.deps
            .fs
            .write_file_atomic(path, f.content.as_bytes(), o)
            .await?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Duration;

    use gitaverse_domain::{HeadState, ObjectFormat, RepoId, RepositoryOperationState};
    use gitaverse_kernel::{AppError, BoxFuture, Message};
    use gitaverse_testing::{FakeClock, InMemoryFileSystem};
    use proptest::prelude::*;

    use super::*;

    // pure.test.ts: init templates
    #[test]
    fn computes_calendar_years_without_date() {
        assert_eq!(year_of(0), 1970);
        assert_eq!(year_of(951_782_400_000), 2000); // 2000-02-29
        assert_eq!(year_of(1_798_761_599_999), 2026); // 2026-12-31T23:59:59.999Z
        assert_eq!(year_of(1_798_761_600_000), 2027);
        assert_eq!(year_of(-1), 1969);
    }

    /// A reference calendar: whole years walked from 1970 (the TS test compared with `Date`).
    fn reference_year(ms: i64) -> i64 {
        let leap = |y: i64| (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
        let year_ms = |y: i64| (if leap(y) { 366 } else { 365 }) * 86_400_000_i64;
        let mut year = 1970;
        let mut start = 0_i64;
        if ms >= 0 {
            while ms >= start + year_ms(year) {
                start += year_ms(year);
                year += 1;
            }
        } else {
            while ms < start {
                year -= 1;
                start -= year_ms(year);
            }
        }
        year
    }

    proptest! {
        // pure.prop.test.ts: yearOf
        #[test]
        fn agrees_with_the_utc_calendar(ms in -62_135_596_800_000_i64..=253_402_300_799_999) {
            prop_assert_eq!(year_of(ms), reference_year(ms));
        }
    }

    type Calls = Arc<Mutex<Vec<(String, GitInitOptions)>>>;

    struct InitOnly {
        bare: bool,
        calls: Calls,
    }

    fn unused<T: Send + 'static>() -> BoxFuture<'static, Result<T>> {
        Box::pin(std::future::ready(Err(AppError::new(
            ErrorCode::Unsupported,
            Message::new("k", "f"),
        ))))
    }

    impl RepositoryDiscoveryPort for InitOnly {
        fn discover<'a>(
            &'a self,
            _path: &'a Path,
            _opts: &'a CallOptions,
        ) -> BoxFuture<'a, Result<RepositoryInfo>> {
            unused()
        }

        fn head<'a>(
            &'a self,
            _repo: &'a RepositoryInfo,
            _opts: &'a CallOptions,
        ) -> BoxFuture<'a, Result<HeadState>> {
            unused()
        }

        fn operation_state<'a>(
            &'a self,
            _repo: &'a RepositoryInfo,
            _opts: &'a CallOptions,
        ) -> BoxFuture<'a, Result<RepositoryOperationState>> {
            unused()
        }

        fn init<'a>(
            &'a self,
            path: &'a Path,
            init: &'a GitInitOptions,
            _opts: &'a CallOptions,
        ) -> BoxFuture<'a, Result<RepositoryInfo>> {
            let p = path.to_string_lossy().into_owned();
            self.calls.lock().unwrap().push((p.clone(), init.clone()));
            let info = RepositoryInfo {
                id: RepoId::parse("r").unwrap(),
                worktree: (!self.bare).then(|| RepoPath::parse(&p).unwrap()),
                git_dir: RepoPath::parse(&format!("{p}/.git")).unwrap(),
                common_dir: RepoPath::parse(&format!("{p}/.git")).unwrap(),
                is_bare: self.bare,
                is_shallow: false,
                object_format: ObjectFormat::Sha1,
            };
            Box::pin(std::future::ready(Ok(info)))
        }
    }

    fn service(fs: &Arc<InMemoryFileSystem>, bare: bool) -> (InitService, Calls) {
        let calls: Calls = Arc::default();
        let s = InitService::new(InitServiceDeps {
            discovery: Arc::new(InitOnly {
                bare,
                calls: Arc::clone(&calls),
            }),
            fs: Arc::clone(fs) as Arc<dyn FileSystemPort>,
            clock: Arc::new(FakeClock::starting_at(
                Duration::from_hours(499_656), // 2027-01-01T00:00:00Z
                Duration::ZERO,
            )),
        });
        (s, calls)
    }

    fn read(fs: &InMemoryFileSystem, path: &str) -> String {
        String::from_utf8(fs.peek(path).unwrap()).unwrap()
    }

    fn run<T>(f: impl Future<Output = T>) -> T {
        futures_lite::future::block_on(f)
    }

    // pure.test.ts: InitService
    #[test]
    fn writes_the_chosen_templates_after_git_init_year_from_the_clock_default_holder() {
        let fs = Arc::new(InMemoryFileSystem::new());
        fs.seed([("/p/x/.keep".to_owned(), String::new())]);
        let (s, calls) = service(&fs, false);
        let r = run(s.init(
            "/p/x",
            &InitOptions {
                gitignore_templates: vec!["Go".into(), "Go".into()],
                licence: Some("MIT".into()),
                readme: ReadmeChoice::DirectoryName,
                initial_branch: Some("main".into()),
                ..InitOptions::default()
            },
            &CallOptions::default(),
        ))
        .unwrap();
        assert_eq!(
            *calls.lock().unwrap(),
            [(
                "/p/x".to_owned(),
                GitInitOptions {
                    bare: false,
                    initial_branch: Some("main".into()),
                    object_format: None
                }
            )]
        );
        assert_eq!(r.created, [".gitignore", "LICENSE", "README.md"]);
        assert!(read(&fs, "/p/x/LICENSE").contains("Copyright (c) 2027 the authors"));
        assert_eq!(read(&fs, "/p/x/README.md"), "# x\n");
        assert_eq!(
            read(&fs, "/p/x/.gitignore").matches("# --- Go ---").count(),
            1
        );
    }

    #[test]
    fn validates_templates_before_creating_anything() {
        let fs = Arc::new(InMemoryFileSystem::new());
        let (s, calls) = service(&fs, false);
        let o = CallOptions::default();
        let bad_set = InitOptions {
            gitignore_templates: vec!["Cobol".into()],
            ..InitOptions::default()
        };
        assert_eq!(
            run(s.init("/p/y", &bad_set, &o)).unwrap_err().code(),
            ErrorCode::InvalidArgument
        );
        let bad_licence = InitOptions {
            licence: Some(LicenceChoice::id("WTFPL")),
            ..InitOptions::default()
        };
        assert_eq!(
            run(s.init("/p/y", &bad_licence, &o)).unwrap_err().code(),
            ErrorCode::InvalidArgument
        );
        assert!(calls.lock().unwrap().is_empty());
        let none = run(s.init("/p/y", &InitOptions::default(), &o)).unwrap();
        assert_eq!(none.created, Vec::<String>::new());
    }

    #[test]
    fn writes_nothing_into_a_bare_repository() {
        let fs = Arc::new(InMemoryFileSystem::new());
        let (s, _) = service(&fs, true);
        let r = run(s.init(
            "/p/z.git",
            &InitOptions {
                bare: Some(true),
                readme: ReadmeChoice::DirectoryName,
                licence: Some("ISC".into()),
                ..InitOptions::default()
            },
            &CallOptions::default(),
        ))
        .unwrap();
        assert!(r.created.is_empty() && r.skipped.is_empty());
    }
}
