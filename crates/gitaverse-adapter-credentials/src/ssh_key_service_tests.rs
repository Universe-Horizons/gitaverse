//! Port of `ssh-key-service.test.ts`.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use futures_lite::future::{self, yield_now};
use gitaverse_kernel::{BoxFuture, CancellationToken};
use gitaverse_ports::{
    ChildProcessHandle, DirEntry, FileKind, FileStat, ProcessSpec, ProcessStdin,
};
use gitaverse_testing::process::{ArgvMatcher, FakeProcessSpawner};
use gitaverse_testing::{FakeEnv, FakeEnvOptions, FileSystemOp, InMemoryFileSystem};

use super::*;
use crate::types::SshKeyInfo;

const ED: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIGv7sa9zHp6ERWjNzQutNUKYCsqr8eJRePRccirihRot";
const ED_FPR: &str = "SHA256:erzVgcSEG42x5lyXezxGIfDE6iOTAxWFN0Y+d8kGx6c";
const DIR: &str = "/home/test/.ssh";

fn none() -> CallOptions {
    CallOptions::default()
}

fn cancelled_opts() -> CallOptions {
    let token = CancellationToken::new();
    token.cancel();
    CallOptions::with_cancel(token)
}

fn code_of<T>(r: &Result<T>) -> &'static str {
    match r {
        Ok(_) => "ok",
        Err(e) => e.code().as_str(),
    }
}

fn arg_after<'a>(spec: &'a ProcessSpec, flag: &str) -> Option<&'a str> {
    let at = spec.args.iter().position(|a| a == flag)?;
    spec.args.get(at + 1).map(String::as_str)
}

fn env_with(platform: Platform, vars: &[(&str, &str)]) -> FakeEnv {
    FakeEnv::with_options(FakeEnvOptions {
        platform: Some(platform),
        vars: vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned())))
            .collect(),
        ..FakeEnvOptions::default()
    })
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "the value of an optional `passphrase` field"
)]
fn secret(s: &str) -> Option<Secret> {
    Some(Secret::new(s))
}

fn named(name: &str) -> SshKeySpec {
    SshKeySpec {
        name: Some(name.to_owned()),
        ..SshKeySpec::default()
    }
}

fn files(fs: &InMemoryFileSystem) -> Vec<String> {
    let mut paths: Vec<String> = fs
        .list()
        .into_iter()
        .filter(|e| e.kind == FileKind::File)
        .map(|e| e.path)
        .collect();
    paths.sort();
    paths
}

// --- resolveKeySpec ----------------------------------------------------------------------

#[test]
fn applies_defaults() {
    assert_eq!(
        resolve_key_spec(&SshKeySpec::default()).unwrap(),
        ResolvedKeySpec {
            key_type: SshKeyType::Ed25519,
            bits: None,
            name: "id_ed25519".to_owned(),
            comment: None,
        }
    );
    let rsa = resolve_key_spec(&SshKeySpec {
        key_type: Some(SshKeyType::Rsa),
        ..SshKeySpec::default()
    })
    .unwrap();
    assert_eq!((rsa.bits, rsa.name.as_str()), (Some(3072), "id_rsa"));
    let ecdsa = resolve_key_spec(&SshKeySpec {
        key_type: Some(SshKeyType::Ecdsa),
        ..SshKeySpec::default()
    })
    .unwrap();
    assert_eq!((ecdsa.bits, ecdsa.name.as_str()), (Some(256), "id_ecdsa"));
}

#[test]
fn rejects_a_spec_naming_the_field() {
    // TS rows `type: 'dsa'` and `bits: 4096.5` have no Rust input (`SshKeyType`, `u32`).
    let rsa = |bits| SshKeySpec {
        key_type: Some(SshKeyType::Rsa),
        bits: Some(bits),
        ..SshKeySpec::default()
    };
    let comment = |c: &str| SshKeySpec {
        comment: Some(c.to_owned()),
        ..SshKeySpec::default()
    };
    let pass = |p: &str| SshKeySpec {
        passphrase: secret(p),
        ..SshKeySpec::default()
    };
    let long_name = "x".repeat(101);
    let long_comment = "x".repeat(257);
    let long_pass = format!("spec-{}", "x".repeat(1020));
    let cases: Vec<(SshKeySpec, &str)> = vec![
        (rsa(1024), "bits"),
        (rsa(99_999), "bits"),
        (
            SshKeySpec {
                key_type: Some(SshKeyType::Ecdsa),
                bits: Some(255),
                ..SshKeySpec::default()
            },
            "bits",
        ),
        (named(""), "name"),
        (named("../evil"), "name"),
        (named("a/b"), "name"),
        (named("a\\b"), "name"),
        (named("-oProxyCommand=x"), "name"),
        (named(".hidden"), "name"),
        (named("a..b"), "name"),
        (named("key.pub"), "name"),
        (named("trailing."), "name"),
        (named(&long_name), "name"),
        (named("new\nline"), "name"),
        (comment("a\nb"), "comment"),
        (comment("a\u{2028}b"), "comment"),
        (comment(&long_comment), "comment"),
        (pass("1234"), "passphrase"),
        (pass("spec-abcde\nfgh"), "passphrase"),
        (pass(&long_pass), "passphrase"),
    ];
    for (spec, field) in cases {
        let r = resolve_key_spec(&spec);
        assert_eq!(code_of(&r), "InvalidArgument", "{spec:?}");
        assert_eq!(
            r.unwrap_err()
                .details()
                .get("field")
                .and_then(|v| v.as_str().map(str::to_owned))
                .as_deref(),
            Some(field)
        );
    }
}

#[test]
fn accepts_unicode_names_comments_with_shell_metacharacters_and_an_empty_comment() {
    let ok = |spec: SshKeySpec| code_of(&resolve_key_spec(&spec));
    assert_eq!(
        ok(SshKeySpec {
            comment: Some("a $(b) `c` ; | & \"d\"".to_owned()),
            ..named("clé 日本")
        }),
        "ok"
    );
    assert_eq!(
        ok(SshKeySpec {
            comment: Some(String::new()),
            ..named("k")
        }),
        "ok"
    );
    assert_eq!(
        ok(SshKeySpec {
            passphrase: secret("12345"),
            ..SshKeySpec::default()
        }),
        "ok"
    );
}

#[test]
fn never_echoes_the_passphrase_in_its_error() {
    let e = resolve_key_spec(&SshKeySpec {
        passphrase: secret("abc\nsecret-xyz"),
        ..SshKeySpec::default()
    })
    .unwrap_err();
    assert!(!serde_json::to_string(&e).unwrap().contains("secret-xyz"));
}

// --- parseAgentList ----------------------------------------------------------------------

fn agent_key(bits: u64, fingerprint: &str, comment: &str, key_type: &str) -> AgentKey {
    AgentKey {
        bits,
        fingerprint: fingerprint.to_owned(),
        comment: comment.to_owned(),
        key_type: key_type.to_owned(),
    }
}

#[test]
fn parses_identities_with_spaces_and_parentheses_in_the_comment() {
    assert_eq!(
        parse_agent_list(&format!(
            "256 {ED_FPR} golden@example (ED25519)\n3072 SHA256:abc my key (work) (RSA)\nThe agent has no identities.\n"
        )),
        [
            agent_key(256, ED_FPR, "golden@example", "ED25519"),
            agent_key(3072, "SHA256:abc", "my key (work)", "RSA"),
        ]
    );
}

#[test]
fn handles_crlf_empty_comments_and_garbage() {
    assert_eq!(
        parse_agent_list("256 SHA256:x  (ED25519)\r\n"),
        [agent_key(256, "SHA256:x", "", "ED25519")]
    );
    assert_eq!(parse_agent_list(""), []);
    assert_eq!(
        parse_agent_list("Error connecting to agent: No such file or directory\n"),
        []
    );
    // Rust-only: the greedy `.*` keeps all but the last space before `(`.
    assert_eq!(
        parse_agent_list("256 SHA256:x a   (ED25519)")[0].comment,
        "a  "
    );
    assert_eq!(parse_agent_list("256 SHA256:x (ED25519)"), []);
}

// --- generate ----------------------------------------------------------------------------

type RenameHook = Box<dyn Fn(&Path, &Path, usize) -> bool + Send + Sync>;

/// [`InMemoryFileSystem`] whose `rename` can be made to fail (TS replaced `fs.rename`).
struct HookedFs {
    inner: Arc<InMemoryFileSystem>,
    renames: AtomicUsize,
    fail_rename: Mutex<Option<RenameHook>>,
}

impl HookedFs {
    fn fail_rename_when(&self, hook: impl Fn(&Path, &Path, usize) -> bool + Send + Sync + 'static) {
        *self.fail_rename.lock().unwrap() = Some(Box::new(hook));
    }
}

impl FileSystemPort for HookedFs {
    fn read_file<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<u8>>> {
        self.inner.read_file(path, opts)
    }
    fn read_text<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<String>> {
        self.inner.read_text(path, opts)
    }
    fn write_file_atomic<'a>(
        &'a self,
        path: &'a Path,
        data: &'a [u8],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.write_file_atomic(path, data, opts)
    }
    fn stat<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<FileStat>>> {
        self.inner.stat(path, opts)
    }
    fn read_dir<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<DirEntry>>> {
        self.inner.read_dir(path, opts)
    }
    fn mkdirp<'a>(&'a self, path: &'a Path, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        self.inner.mkdirp(path, opts)
    }
    fn remove<'a>(
        &'a self,
        path: &'a Path,
        remove: &'a RemoveOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.inner.remove(path, remove, opts)
    }
    fn realpath<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<PathBuf>> {
        self.inner.realpath(path, opts)
    }
    fn rename<'a>(
        &'a self,
        from: &'a Path,
        to: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        let n = self.renames.fetch_add(1, Ordering::SeqCst) + 1;
        let fail = self
            .fail_rename
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|hook| hook(from, to, n));
        if fail {
            return Box::pin(std::future::ready(Err(AppError::new(
                ErrorCode::Io,
                Message::new("test.rename", "rename failed"),
            ))));
        }
        self.inner.rename(from, to, opts)
    }
    fn exists<'a>(&'a self, path: &'a Path, opts: &'a CallOptions) -> BoxFuture<'a, bool> {
        self.inner.exists(path, opts)
    }
}

/// Plays the real keygen's file effects against the in-memory file system.
struct FakeKeygen {
    fs: Arc<InMemoryFileSystem>,
    inner: FakeProcessSpawner,
    fail: bool,
    /// Seeds only the private half with this text (TS: the cancellation case's own spawner).
    half: Option<&'static str>,
}

impl ProcessSpawnerPort for FakeKeygen {
    fn spawn(&self, spec: &ProcessSpec, opts: &CallOptions) -> Result<ChildProcessHandle> {
        if let Some(f) = arg_after(spec, "-f") {
            if let Some(half) = self.half {
                self.fs.seed([(f.to_owned(), half.to_owned())]);
            } else if !self.fail {
                let comment = arg_after(spec, "-C").unwrap_or("");
                self.fs.seed([
                    (f.to_owned(), "PRIVATE".to_owned()),
                    (format!("{f}.pub"), format!("{ED} {comment}\n")),
                ]);
            }
        }
        self.inner.spawn(spec, opts)
    }
}

struct Gen {
    fs: Arc<InMemoryFileSystem>,
    hooked: Arc<HookedFs>,
    inner: FakeProcessSpawner,
    svc: SshKeyService,
}

#[derive(Default)]
struct GenOptions {
    fail: bool,
    hang: bool,
    half: Option<&'static str>,
    askpass: Option<AskpassFactory>,
    vars: Vec<(&'static str, &'static str)>,
}

fn is_keygen() -> ArgvMatcher {
    ArgvMatcher::predicate(|s: &ProcessSpec| s.executable == Path::new("ssh-keygen"))
}

fn gen_setup(opts: GenOptions) -> Gen {
    let fs = Arc::new(InMemoryFileSystem::new());
    let hooked = Arc::new(HookedFs {
        inner: Arc::clone(&fs),
        renames: AtomicUsize::new(0),
        fail_rename: Mutex::new(None),
    });
    let mut vars = vec![("PATH", "/usr/bin")];
    vars.extend(opts.vars);
    let inner = FakeProcessSpawner::new();
    let response = inner.on(is_keygen());
    if opts.fail {
        response.stderr("ssh-keygen: boom\n").exit(1);
    } else if opts.hang {
        response.hang();
    }
    let spawner = FakeKeygen {
        fs: Arc::clone(&fs),
        inner: inner.clone(),
        fail: opts.fail,
        half: opts.half,
    };
    let svc = SshKeyService::new(
        SshKeyServiceDeps {
            spawner: Arc::new(spawner),
            env: Arc::new(env_with(Platform::Linux, &vars)),
            fs: hooked.clone(),
            clock: None,
        },
        SshKeyServiceOptions {
            askpass: opts.askpass,
            ..SshKeyServiceOptions::default()
        },
    );
    Gen {
        fs,
        hooked,
        inner,
        svc,
    }
}

fn generate(g: &Gen, spec: &SshKeySpec) -> Result<SshKeyInfo> {
    smol::block_on(g.svc.generate(spec, &none()))
}

fn work_pair(g: &Gen) {
    g.fs.seed([
        (format!("{DIR}/work"), "old".to_owned()),
        (format!("{DIR}/work.pub"), format!("{ED} old\n")),
    ]);
}

#[test]
fn creates_the_pair_under_a_staging_name_then_moves_it_into_place() {
    let g = gen_setup(GenOptions::default());
    let key = generate(
        &g,
        &SshKeySpec {
            comment: Some("me@work".to_owned()),
            ..named("work")
        },
    )
    .unwrap();
    assert_eq!(key.name, "work");
    assert_eq!(key.path, PathBuf::from(format!("{DIR}/work")));
    assert_eq!(key.comment, "me@work");
    assert_eq!(key.fingerprint, ED_FPR);
    assert!(key.has_private_key);
    let call = &g.inner.calls()[0];
    let args = call.args();
    assert_eq!(&args[..3], ["-q", "-t", "ed25519"]);
    assert_eq!(arg_after(&call.spec, "-N"), Some(""));
    let staging = arg_after(&call.spec, "-f").unwrap();
    let suffix = staging.strip_prefix("/home/test/.ssh/.work.new-").unwrap();
    assert_eq!(suffix.len(), 12);
    assert!(
        suffix
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    );
    assert_eq!(
        files(&g.fs),
        [format!("{DIR}/work"), format!("{DIR}/work.pub")]
    );
    assert_eq!(
        g.fs.peek_text(&format!("{DIR}/work")).as_deref(),
        Some("PRIVATE")
    );
    assert!(!g.fs.list().iter().any(|e| e.path.contains(".new-")));
}

#[test]
fn passes_type_bits_and_the_comment_as_separate_arguments_no_shell_no_injection() {
    let g = gen_setup(GenOptions::default());
    generate(
        &g,
        &SshKeySpec {
            key_type: Some(SshKeyType::Rsa),
            bits: Some(4096),
            comment: Some("$(rm -rf ~) `x` ; \"q\"".to_owned()),
            ..named("r")
        },
    )
    .unwrap();
    let call = &g.inner.calls()[0];
    assert_eq!(&call.args()[..5], ["-q", "-t", "rsa", "-b", "4096"]);
    assert_eq!(arg_after(&call.spec, "-C"), Some("$(rm -rf ~) `x` ; \"q\""));
    assert_eq!(call.spec.stdin, ProcessStdin::Bytes(Vec::new()));
}

#[test]
fn an_ecdsa_key_passes_its_curve_size() {
    let g = gen_setup(GenOptions::default());
    generate(
        &g,
        &SshKeySpec {
            key_type: Some(SshKeyType::Ecdsa),
            bits: Some(384),
            ..named("e")
        },
    )
    .unwrap();
    assert_eq!(
        &g.inner.calls()[0].args()[..5],
        ["-q", "-t", "ecdsa", "-b", "384"]
    );
}

#[test]
fn refuses_to_overwrite_an_existing_key_private_or_public_half() {
    let g = gen_setup(GenOptions::default());
    g.fs.seed([(format!("{DIR}/work"), "old")]);
    assert_eq!(code_of(&generate(&g, &named("work"))), "WouldOverwrite");
    g.fs.seed([(format!("{DIR}/other.pub"), format!("{ED}\n"))]);
    assert_eq!(code_of(&generate(&g, &named("other"))), "WouldOverwrite");
    assert!(g.inner.calls().is_empty());
    assert_eq!(
        g.fs.peek_text(&format!("{DIR}/work")).as_deref(),
        Some("old")
    );
}

#[test]
fn overwrite_replaces_the_pair() {
    let g = gen_setup(GenOptions::default());
    work_pair(&g);
    let key = generate(
        &g,
        &SshKeySpec {
            overwrite: true,
            comment: Some("new".to_owned()),
            ..named("work")
        },
    )
    .unwrap();
    assert_eq!(key.comment, "new");
    assert_eq!(
        g.fs.peek_text(&format!("{DIR}/work")).as_deref(),
        Some("PRIVATE")
    );
}

#[test]
fn a_failing_ssh_keygen_leaves_ssh_untouched_including_a_pre_existing_key_under_overwrite() {
    let g = gen_setup(GenOptions {
        fail: true,
        ..GenOptions::default()
    });
    work_pair(&g);
    let r = generate(
        &g,
        &SshKeySpec {
            overwrite: true,
            ..named("work")
        },
    );
    assert_eq!(code_of(&r), "Io");
    assert_eq!(r.unwrap_err().details().exit_code(), Some(1));
    assert_eq!(
        files(&g.fs),
        [format!("{DIR}/work"), format!("{DIR}/work.pub")]
    );
    assert_eq!(
        g.fs.peek_text(&format!("{DIR}/work")).as_deref(),
        Some("old")
    );
}

#[test]
fn cleans_staging_files_when_cancelled_while_ssh_keygen_runs() {
    let g = gen_setup(GenOptions {
        hang: true,
        half: Some("half"),
        ..GenOptions::default()
    });
    let token = CancellationToken::new();
    let opts = CallOptions::with_cancel(token.clone());
    let spec = named("k");
    let (r, ()) = smol::block_on(future::zip(g.svc.generate(&spec, &opts), async {
        for _ in 0..8 {
            yield_now().await;
        }
        token.cancel();
    }));
    assert_eq!(code_of(&r), "Cancelled");
    assert_eq!(files(&g.fs), [] as [String; 0]);
}

#[test]
fn is_cancelled_before_doing_anything_when_the_token_is_already_cancelled() {
    let g = gen_setup(GenOptions::default());
    let r = smol::block_on(g.svc.generate(&SshKeySpec::default(), &cancelled_opts()));
    assert_eq!(code_of(&r), "Cancelled");
    assert!(g.inner.calls().is_empty());
}

#[test]
fn rejects_an_invalid_spec_without_touching_the_file_system() {
    let g = gen_setup(GenOptions::default());
    assert_eq!(code_of(&generate(&g, &named("../x"))), "InvalidArgument");
    assert_eq!(g.fs.list(), []);
    assert!(g.inner.calls().is_empty());
}

#[test]
fn a_missing_ssh_keygen_is_not_found_and_leaves_nothing_behind() {
    let fs = Arc::new(InMemoryFileSystem::new());
    let inner = FakeProcessSpawner::new();
    inner
        .on(ArgvMatcher::predicate(|_| true))
        .spawn_error(ErrorCode::NotFound);
    let svc = SshKeyService::new(
        SshKeyServiceDeps {
            spawner: Arc::new(inner),
            env: Arc::new(FakeEnv::new()),
            fs: fs.clone(),
            clock: None,
        },
        SshKeyServiceOptions::default(),
    );
    let r = smol::block_on(svc.generate(&named("k"), &none()));
    assert_eq!(code_of(&r), "NotFound");
    assert_eq!(files(&fs), [] as [String; 0]);
}

#[test]
fn reports_a_file_system_failure_while_moving_the_key_into_place_and_rolls_back() {
    let g = gen_setup(GenOptions::default());
    g.fs.fail_next(FileSystemOp::Rename, ErrorCode::Io);
    assert_eq!(code_of(&generate(&g, &named("k"))), "Io");
    assert_eq!(files(&g.fs), [] as [String; 0]);
}

#[test]
fn removes_the_new_private_key_when_the_public_half_cannot_be_moved() {
    let g = gen_setup(GenOptions::default());
    // First rename (private) succeeds, the second one fails.
    g.hooked.fail_rename_when(|_, _, n| n == 2);
    assert_eq!(code_of(&generate(&g, &named("k"))), "Io");
    assert_eq!(files(&g.fs), [] as [String; 0]);
}

#[test]
fn overwrite_when_the_new_public_half_cannot_be_moved_the_old_pair_is_restored() {
    let g = gen_setup(GenOptions::default());
    work_pair(&g);
    let final_pub = PathBuf::from(format!("{DIR}/work.pub"));
    g.hooked.fail_rename_when(move |from, to, _| {
        let from = from.to_string_lossy();
        from.ends_with(".pub") && to == final_pub && !from.contains(".old")
    });
    let r = generate(
        &g,
        &SshKeySpec {
            overwrite: true,
            ..named("work")
        },
    );
    assert_eq!(code_of(&r), "Io");
    assert_eq!(
        files(&g.fs),
        [format!("{DIR}/work"), format!("{DIR}/work.pub")]
    );
    assert_eq!(
        g.fs.peek_text(&format!("{DIR}/work")).as_deref(),
        Some("old")
    );
    assert_eq!(
        g.fs.peek_text(&format!("{DIR}/work.pub")),
        Some(format!("{ED} old\n"))
    );
}

#[test]
fn overwrite_failing_to_set_the_old_pair_aside_changes_nothing() {
    let g = gen_setup(GenOptions::default());
    work_pair(&g);
    let old_pub = PathBuf::from(format!("{DIR}/work.pub"));
    g.hooked.fail_rename_when(move |from, _, _| from == old_pub);
    let r = generate(
        &g,
        &SshKeySpec {
            overwrite: true,
            ..named("work")
        },
    );
    assert_eq!(code_of(&r), "Io");
    assert_eq!(
        files(&g.fs),
        [format!("{DIR}/work"), format!("{DIR}/work.pub")]
    );
    assert_eq!(
        g.fs.peek_text(&format!("{DIR}/work")).as_deref(),
        Some("old")
    );
}

#[test]
fn overwrite_of_a_lone_public_key_leaves_no_backup_behind_on_success() {
    let g = gen_setup(GenOptions::default());
    g.fs.seed([(format!("{DIR}/work.pub"), format!("{ED} old\n"))]);
    let r = generate(
        &g,
        &SshKeySpec {
            overwrite: true,
            comment: Some("new".to_owned()),
            ..named("work")
        },
    );
    assert_eq!(code_of(&r), "ok");
    assert_eq!(
        files(&g.fs),
        [format!("{DIR}/work"), format!("{DIR}/work.pub")]
    );
    assert_eq!(
        g.fs.peek_text(&format!("{DIR}/work.pub")),
        Some(format!("{ED} new\n"))
    );
}

fn recording_askpass(
    created: &Arc<Mutex<Vec<String>>>,
    disposed: &Arc<Mutex<Vec<String>>>,
) -> AskpassFactory {
    let created = Arc::clone(created);
    let disposed = Arc::clone(disposed);
    Arc::new(move |tmp: PathBuf, platform: Platform| {
        assert_eq!(tmp, PathBuf::from("/tmp"));
        assert_eq!(platform, Platform::Linux);
        created.lock().unwrap().push("/tmp/askpass.sh".to_owned());
        let disposed = Arc::clone(&disposed);
        let script = AskpassScript::new(PathBuf::from("/tmp/askpass.sh"), move || {
            disposed.lock().unwrap().push("/tmp/askpass.sh".to_owned());
        });
        Box::pin(std::future::ready(Ok(script)))
    })
}

#[test]
fn a_passphrase_goes_through_an_askpass_script_and_the_environment_never_argv() {
    let created = Arc::new(Mutex::new(Vec::new()));
    let disposed = Arc::new(Mutex::new(Vec::new()));
    let g = gen_setup(GenOptions {
        askpass: Some(recording_askpass(&created, &disposed)),
        vars: vec![("DISPLAY", ":7"), (PASSPHRASE_VARIABLE, "stale")],
        ..GenOptions::default()
    });
    generate(
        &g,
        &SshKeySpec {
            passphrase: secret("correct horse battery"),
            ..named("p")
        },
    )
    .unwrap();
    let spec = g.inner.calls()[0].spec.clone();
    assert!(!spec.args.join(" ").contains("correct horse"));
    assert!(!spec.args.iter().any(|a| a == "-N"));
    assert_eq!(spec.env["SSH_ASKPASS"], "/tmp/askpass.sh");
    assert_eq!(spec.env["SSH_ASKPASS_REQUIRE"], "force");
    assert_eq!(spec.env["DISPLAY"], ":7");
    assert_eq!(spec.env[PASSPHRASE_VARIABLE], "correct horse battery");
    assert_eq!(*disposed.lock().unwrap(), *created.lock().unwrap());
    assert_eq!(disposed.lock().unwrap().len(), 1);
}

#[test]
fn sets_display_for_old_openssh_only_when_missing_and_disposes_the_script_on_failure() {
    let created = Arc::new(Mutex::new(Vec::new()));
    let disposed = Arc::new(Mutex::new(Vec::new()));
    let g = gen_setup(GenOptions {
        fail: true,
        askpass: Some(recording_askpass(&created, &disposed)),
        ..GenOptions::default()
    });
    let r = generate(
        &g,
        &SshKeySpec {
            passphrase: secret("12345678-display"),
            ..named("p")
        },
    );
    assert_eq!(code_of(&r), "Io");
    assert_eq!(g.inner.calls()[0].spec.env["DISPLAY"], ":0");
    assert_eq!(disposed.lock().unwrap().len(), 1);
}

#[test]
fn an_askpass_failure_aborts_before_spawning() {
    let failing: AskpassFactory = Arc::new(|_, _| {
        Box::pin(std::future::ready(Err(AppError::new(
            ErrorCode::Io,
            Message::new("test.askpass", "no helper"),
        ))))
    });
    let g = gen_setup(GenOptions {
        askpass: Some(failing),
        ..GenOptions::default()
    });
    let r = generate(
        &g,
        &SshKeySpec {
            passphrase: secret("12345678-failing"),
            ..named("p")
        },
    );
    assert_eq!(code_of(&r), "Io");
    assert!(g.inner.calls().is_empty());
}

#[test]
fn never_sets_or_alters_git_ssh_command() {
    let with_it = gen_setup(GenOptions {
        vars: vec![("GIT_SSH_COMMAND", "ssh -F /my/config")],
        ..GenOptions::default()
    });
    generate(&with_it, &named("k")).unwrap();
    assert_eq!(
        with_it.inner.calls()[0].spec.env["GIT_SSH_COMMAND"],
        "ssh -F /my/config"
    );
    let without = gen_setup(GenOptions::default());
    generate(&without, &named("k")).unwrap();
    assert!(
        !without.inner.calls()[0]
            .spec
            .env
            .contains_key("GIT_SSH_COMMAND")
    );
}

// --- agentStatus -------------------------------------------------------------------------

const SSH_ADD_OK: &str =
    "256 SHA256:erzVgcSEG42x5lyXezxGIfDE6iOTAxWFN0Y+d8kGx6c golden@example (ED25519)\n";

struct Agent {
    spawner: FakeProcessSpawner,
    svc: SshKeyService,
}

fn agent_setup(platform: Platform, vars: &[(&str, &str)], seed: &[&str]) -> Agent {
    let spawner = FakeProcessSpawner::new();
    let fs = if platform == Platform::Win32 {
        InMemoryFileSystem::windows()
    } else {
        InMemoryFileSystem::new()
    };
    for path in seed {
        fs.seed([(*path, "")]);
    }
    let svc = SshKeyService::new(
        SshKeyServiceDeps {
            spawner: Arc::new(spawner.clone()),
            env: Arc::new(env_with(platform, vars)),
            fs: Arc::new(fs),
            clock: None,
        },
        SshKeyServiceOptions::default(),
    );
    Agent { spawner, svc }
}

fn status(a: &Agent) -> SshAgentStatus {
    smol::block_on(a.svc.agent_status(&none())).unwrap()
}

fn exe(name: &'static str) -> ArgvMatcher {
    ArgvMatcher::predicate(move |s: &ProcessSpec| s.executable == Path::new(name))
}

fn golden_key() -> AgentKey {
    agent_key(256, ED_FPR, "golden@example", "ED25519")
}

#[test]
fn no_ssh_auth_sock_means_no_agent() {
    for platform in [Platform::Linux, Platform::Darwin] {
        let a = agent_setup(platform, &[], &[]);
        assert_eq!(
            status(&a),
            SshAgentStatus {
                platform,
                agents: Vec::new(),
                available: false,
                git_ssh_command: None,
                uses_plink: false,
            }
        );
        assert!(a.spawner.calls().is_empty());
    }
}

#[test]
fn ssh_auth_sock_with_a_live_agent_lists_identities() {
    let a = agent_setup(
        Platform::Linux,
        &[("SSH_AUTH_SOCK", "/run/agent.sock")],
        &["/run/agent.sock"],
    );
    a.spawner.on(exe("ssh-add")).stdout(SSH_ADD_OK);
    let st = status(&a);
    assert!(st.available);
    assert_eq!(
        st.agents,
        [SshAgentInfo {
            kind: SshAgentKind::SshAgent,
            running: true,
            socket: Some("/run/agent.sock".to_owned()),
            keys: Some(vec![golden_key()]),
            service: None,
        }]
    );
    assert_eq!(a.spawner.calls()[0].args(), ["-l", "-E", "sha256"]);
}

#[test]
fn an_agent_without_identities_is_running_with_an_empty_list_ssh_add_exit_1() {
    let a = agent_setup(Platform::Linux, &[("SSH_AUTH_SOCK", "/s")], &["/s"]);
    a.spawner
        .on(exe("ssh-add"))
        .stdout("The agent has no identities.\n")
        .exit(1);
    let st = status(&a);
    assert!(st.agents[0].running);
    assert_eq!(st.agents[0].keys, Some(Vec::new()));
}

#[test]
fn a_stale_ssh_auth_sock_no_such_socket_is_reported_as_not_running_without_spawning() {
    let a = agent_setup(Platform::Linux, &[("SSH_AUTH_SOCK", "/gone.sock")], &[]);
    let st = status(&a);
    assert!(!st.available);
    assert_eq!(
        st.agents[0],
        SshAgentInfo {
            kind: SshAgentKind::SshAgent,
            running: false,
            socket: Some("/gone.sock".to_owned()),
            keys: None,
            service: None,
        }
    );
    assert!(a.spawner.calls().is_empty());
}

#[test]
fn ssh_add_exit_2_cannot_connect_means_not_running() {
    let a = agent_setup(Platform::Linux, &[("SSH_AUTH_SOCK", "/s")], &["/s"]);
    a.spawner
        .on(exe("ssh-add"))
        .stderr("Error connecting to agent: Connection refused\n")
        .exit(2);
    let st = status(&a);
    assert!(!st.agents[0].running);
    assert_eq!(st.agents[0].keys, None);
}

#[test]
fn a_missing_ssh_add_still_reports_the_existing_socket_as_running_keys_unknown() {
    let a = agent_setup(Platform::Linux, &[("SSH_AUTH_SOCK", "/s")], &["/s"]);
    a.spawner
        .on(exe("ssh-add"))
        .spawn_error(ErrorCode::NotFound);
    let st = status(&a);
    assert!(st.agents[0].running);
    assert_eq!(st.agents[0].keys, None);
}

#[test]
fn reports_git_ssh_command_verbatim_and_ignores_an_empty_one() {
    let a = agent_setup(
        Platform::Linux,
        &[(
            "GIT_SSH_COMMAND",
            "ssh -i ~/.ssh/work -o IdentitiesOnly=yes",
        )],
        &[],
    );
    assert_eq!(
        status(&a).git_ssh_command.as_deref(),
        Some("ssh -i ~/.ssh/work -o IdentitiesOnly=yes")
    );
    let b = agent_setup(Platform::Linux, &[("GIT_SSH_COMMAND", "")], &[]);
    assert_eq!(status(&b).git_ssh_command, None);
}

#[test]
fn git_ssh_uses_plink() {
    for (git_ssh, expected) in [
        ("C:\\Program Files\\PuTTY\\plink.exe", true),
        ("plink", true),
        ("C:\\TortoiseGit\\bin\\TortoisePlink.exe", true),
        ("/usr/bin/ssh", false),
        ("/opt/plinker", false),
    ] {
        let a = agent_setup(Platform::Linux, &[("GIT_SSH", git_ssh)], &[]);
        assert_eq!(status(&a).uses_plink, expected, "{git_ssh}");
    }
}

#[test]
fn windows_openssh_agent_running_service_and_keys_and_pageant_absent() {
    let a = agent_setup(Platform::Win32, &[], &[]);
    a.spawner.on(exe("ssh-add")).stdout(SSH_ADD_OK);
    a.spawner
        .on(exe("sc.exe"))
        .stdout("SERVICE_NAME: ssh-agent\r\n        STATE              : 4  RUNNING\r\n");
    a.spawner
        .on(exe("tasklist.exe"))
        .stdout("INFO: No tasks are running which match the specified criteria.\r\n");
    assert_eq!(
        status(&a).agents,
        [SshAgentInfo {
            kind: SshAgentKind::WindowsOpenssh,
            running: true,
            socket: None,
            keys: Some(vec![golden_key()]),
            service: Some(ServiceState::Running),
        }]
    );
}

#[test]
fn windows_service_stopped_not_running_with_the_reason() {
    let a = agent_setup(Platform::Win32, &[], &[]);
    a.spawner
        .on(exe("ssh-add"))
        .stderr("Error connecting to agent: No such file or directory\r\n")
        .exit(2);
    a.spawner
        .on(exe("sc.exe"))
        .stdout("STATE              : 1  STOPPED\r\n");
    a.spawner.on(exe("tasklist.exe")).stdout("");
    let st = status(&a);
    assert_eq!(st.agents[0].kind, SshAgentKind::WindowsOpenssh);
    assert!(!st.agents[0].running);
    assert_eq!(st.agents[0].service, Some(ServiceState::Stopped));
    assert!(!st.available);
}

#[test]
fn windows_service_not_installed() {
    let a = agent_setup(Platform::Win32, &[], &[]);
    a.spawner
        .on(exe("ssh-add"))
        .spawn_error(ErrorCode::NotFound);
    a.spawner
        .on(exe("sc.exe"))
        .stderr("[SC] EnumQueryServicesStatus:OpenService FAILED 1060:\r\nThe specified service does not exist as an installed service.\r\n")
        .exit(1060);
    a.spawner.on(exe("tasklist.exe")).stdout("");
    let st = status(&a);
    assert!(!st.agents[0].running);
    assert_eq!(st.agents[0].service, Some(ServiceState::NotInstalled));
}

#[test]
fn windows_ssh_add_missing_but_the_service_runs_running_keys_unknown() {
    let a = agent_setup(Platform::Win32, &[], &[]);
    a.spawner
        .on(exe("ssh-add"))
        .spawn_error(ErrorCode::NotFound);
    a.spawner
        .on(exe("sc.exe"))
        .stdout("STATE              : 4  RUNNING\r\n");
    a.spawner.on(exe("tasklist.exe")).stdout("");
    let st = status(&a);
    assert!(st.agents[0].running);
    assert_eq!(st.agents[0].keys, None);
    assert_eq!(st.agents[0].service, Some(ServiceState::Running));
}

#[test]
fn windows_ssh_add_failing_to_start_for_another_reason_is_not_an_error() {
    let a = agent_setup(Platform::Win32, &[], &[]);
    a.spawner.on(exe("ssh-add")).spawn_error(ErrorCode::Io);
    a.spawner
        .on(exe("sc.exe"))
        .stdout("STATE              : 1  STOPPED\r\n");
    a.spawner.on(exe("tasklist.exe")).stdout("");
    let st = status(&a);
    assert_eq!(st.agents[0].kind, SshAgentKind::WindowsOpenssh);
    assert!(!st.agents[0].running);
    assert_eq!(st.agents[0].keys, None);
}

#[test]
fn windows_detects_pageant_from_the_process_list() {
    let a = agent_setup(Platform::Win32, &[], &[]);
    a.spawner
        .on(exe("ssh-add"))
        .spawn_error(ErrorCode::NotFound);
    a.spawner.on(exe("sc.exe")).spawn_error(ErrorCode::NotFound);
    a.spawner
        .on(exe("tasklist.exe"))
        .stdout("\"pageant.exe\",\"4321\",\"Console\",\"1\",\"5,120 K\"\r\n");
    let st = status(&a);
    assert!(st.agents.contains(&SshAgentInfo {
        kind: SshAgentKind::Pageant,
        running: true,
        socket: None,
        keys: None,
        service: None,
    }));
    assert!(st.available);
}

#[test]
fn windows_a_ssh_auth_sock_msys_cygwin_agent_is_probed_with_ssh_add() {
    let a = agent_setup(
        Platform::Win32,
        &[("SSH_AUTH_SOCK", "/tmp/ssh-x/agent.1")],
        &[],
    );
    a.spawner.on(exe("ssh-add")).stdout(SSH_ADD_OK);
    a.spawner.on(exe("tasklist.exe")).stdout("");
    let st = status(&a);
    assert_eq!(st.agents[0].kind, SshAgentKind::WindowsOpenssh);
    assert!(st.agents[0].running);
    assert_eq!(st.agents[0].socket.as_deref(), Some("/tmp/ssh-x/agent.1"));
}

#[test]
fn windows_variable_names_are_matched_case_insensitively() {
    let a = agent_setup(
        Platform::Win32,
        &[("ssh_auth_sock", "/tmp/a"), ("git_ssh_command", "plink -x")],
        &[],
    );
    a.spawner.on(exe("ssh-add")).stdout(SSH_ADD_OK);
    a.spawner.on(exe("tasklist.exe")).stdout("");
    let st = status(&a);
    assert_eq!(st.git_ssh_command.as_deref(), Some("plink -x"));
    assert_eq!(st.agents[0].socket.as_deref(), Some("/tmp/a"));
}

#[test]
fn cancellation_is_the_only_error() {
    let a = agent_setup(Platform::Linux, &[("SSH_AUTH_SOCK", "/s")], &["/s"]);
    let r = smol::block_on(a.svc.agent_status(&cancelled_opts()));
    assert_eq!(code_of(&r), "Cancelled");
}

#[test]
fn cancelling_a_hanging_ssh_add_returns_cancelled() {
    let a = agent_setup(Platform::Linux, &[("SSH_AUTH_SOCK", "/s")], &["/s"]);
    a.spawner.on(exe("ssh-add")).hang();
    let token = CancellationToken::new();
    let opts = CallOptions::with_cancel(token.clone());
    let (r, ()) = smol::block_on(future::zip(a.svc.agent_status(&opts), async {
        for _ in 0..8 {
            yield_now().await;
        }
        token.cancel();
    }));
    assert_eq!(code_of(&r), "Cancelled");
}

#[test]
fn never_alters_git_ssh_command_in_the_ssh_add_environment() {
    let a = agent_setup(
        Platform::Linux,
        &[("SSH_AUTH_SOCK", "/s"), ("GIT_SSH_COMMAND", "ssh -v")],
        &["/s"],
    );
    a.spawner.on(exe("ssh-add")).stdout(SSH_ADD_OK);
    status(&a);
    let env = &a.spawner.calls()[0].spec.env;
    assert_eq!(env["GIT_SSH_COMMAND"], "ssh -v");
    assert_eq!(env["SSH_AUTH_SOCK"], "/s");
    assert_eq!(env["LC_ALL"], "C");
}

// --- list --------------------------------------------------------------------------------

#[test]
fn delegates_to_the_ssh_listing() {
    let fs = InMemoryFileSystem::new();
    fs.seed([(format!("{DIR}/a.pub"), format!("{ED} x\n"))]);
    let svc = SshKeyService::new(
        SshKeyServiceDeps {
            spawner: Arc::new(FakeProcessSpawner::new()),
            env: Arc::new(FakeEnv::new()),
            fs: Arc::new(fs),
            clock: None,
        },
        SshKeyServiceOptions::default(),
    );
    let names: Vec<String> = smol::block_on(svc.list(&none()))
        .unwrap()
        .into_iter()
        .map(|k| k.name)
        .collect();
    assert_eq!(names, ["a"]);
}

#[test]
fn the_service_futures_are_send() {
    // Rust-only: coding standards §9 (every public future is `Send`).
    fn assert_send<T: Send>(_: &T) {}
    let g = gen_setup(GenOptions::default());
    let spec = SshKeySpec::default();
    let opts = none();
    assert_send(&g.svc.generate(&spec, &opts));
    assert_send(&g.svc.agent_status(&opts));
    assert_send(&g.svc.list(&opts));
    let hosts =
        crate::RememberedHosts::new(Arc::new(gitaverse_testing::InMemoryDocumentStore::new()));
    assert_send(&hosts.list(&opts));
    assert_send(&hosts.remove(|_| true, &opts));
}
