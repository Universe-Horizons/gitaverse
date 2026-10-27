//! The template catalogue of `InitService` (F-028): `.gitignore` sets, licence texts and the
//! README (port of `local/init-templates.ts`). Licences use `{{year}}` and `{{holder}}`
//! placeholders. Round 1 ships the short permissive licences whose full text is included here
//! verbatim (SPDX ids); long licences (Apache-2.0, GPL, MPL) are a later addition to the
//! catalogue.

/// The `.gitignore` sets of the catalogue, by name, in catalogue order.
pub(crate) const GITIGNORE_ENTRIES: [(&str, &str); 16] = [
    (
        "Node",
        r"# Logs
logs
*.log
npm-debug.log*
yarn-debug.log*
yarn-error.log*
pnpm-debug.log*

# Dependencies
node_modules/
jspm_packages/
.pnpm-store/

# Build output and caches
dist/
build/
coverage/
.nyc_output/
.cache/
.parcel-cache/
.next/
.nuxt/
.turbo/
*.tsbuildinfo
.eslintcache

# Environment
.env
.env.*
!.env.example
",
    ),
    (
        "Python",
        r"# Byte-compiled files
__pycache__/
*.py[cod]
*$py.class

# Packaging
build/
dist/
*.egg-info/
.eggs/
wheels/

# Environments
.env
.venv/
venv/
env/

# Tests and tooling
.pytest_cache/
.mypy_cache/
.ruff_cache/
.tox/
.coverage
htmlcov/
.ipynb_checkpoints/
",
    ),
    (
        "Java",
        r"# Compiled classes and archives
*.class
*.jar
*.war
*.ear
*.nar
hs_err_pid*
replay_pid*

# Logs
*.log
",
    ),
    (
        "Gradle",
        r".gradle/
build/
!gradle/wrapper/gradle-wrapper.jar
",
    ),
    (
        "Maven",
        r"target/
pom.xml.tag
pom.xml.releaseBackup
pom.xml.versionsBackup
release.properties
",
    ),
    (
        "Go",
        r"# Binaries
*.exe
*.exe~
*.dll
*.so
*.dylib
*.test
*.out

# Workspace and vendoring
go.work
go.work.sum
vendor/
",
    ),
    (
        "Rust",
        r"/target/
**/*.rs.bk
*.pdb
",
    ),
    (
        "C",
        r"# Objects and libraries
*.o
*.ko
*.obj
*.elf
*.a
*.la
*.lib
*.so
*.so.*
*.dylib
*.dll

# Executables
*.exe
*.out
*.app

# Debug files
*.dSYM/
*.su
*.idb
*.pdb
",
    ),
    (
        "C++",
        r"# Objects and libraries
*.o
*.obj
*.a
*.lib
*.so
*.dylib
*.dll

# Precompiled headers
*.gch
*.pch

# Executables
*.exe
*.out
*.app

# CMake
CMakeCache.txt
CMakeFiles/
cmake-build-*/
",
    ),
    (
        "VisualStudio",
        r"# Build results
[Dd]ebug/
[Rr]elease/
x64/
x86/
[Bb]in/
[Oo]bj/

# User files
*.suo
*.user
*.userosscache
*.sln.docstates
.vs/

# NuGet
*.nupkg
packages/
",
    ),
    (
        "Ruby",
        r"*.gem
.bundle/
vendor/bundle/
coverage/
log/
tmp/
.byebug_history
",
    ),
    (
        "macOS",
        r".DS_Store
.AppleDouble
.LSOverride
._*
.Spotlight-V100
.Trashes
",
    ),
    (
        "Windows",
        r"Thumbs.db
ehthumbs.db
Desktop.ini
$RECYCLE.BIN/
*.lnk
",
    ),
    (
        "Linux",
        r"*~
.fuse_hidden*
.directory
.Trash-*
.nfs*
",
    ),
    (
        "JetBrains",
        r".idea/
*.iml
*.ipr
*.iws
out/
",
    ),
    (
        "VisualStudioCode",
        r".vscode/*
!.vscode/settings.json
!.vscode/tasks.json
!.vscode/launch.json
!.vscode/extensions.json
*.code-workspace
",
    ),
];

/// The licence texts of the catalogue, by SPDX id, with `{{year}}` and `{{holder}}`.
pub(crate) const LICENCE_ENTRIES: [(&str, &str); 6] = [
    (
        "MIT",
        r#"MIT License

Copyright (c) {{year}} {{holder}}

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
"#,
    ),
    (
        "ISC",
        r#"ISC License

Copyright (c) {{year}} {{holder}}

Permission to use, copy, modify, and/or distribute this software for any
purpose with or without fee is hereby granted, provided that the above
copyright notice and this permission notice appear in all copies.

THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES
WITH REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF
MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR
ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES
WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN
ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF
OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THIS SOFTWARE.
"#,
    ),
    (
        "BSD-2-Clause",
        r#"BSD 2-Clause License

Copyright (c) {{year}}, {{holder}}

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this
   list of conditions and the following disclaimer.

2. Redistributions in binary form must reproduce the above copyright notice,
   this list of conditions and the following disclaimer in the documentation
   and/or other materials provided with the distribution.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE
FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
"#,
    ),
    (
        "BSD-3-Clause",
        r#"BSD 3-Clause License

Copyright (c) {{year}}, {{holder}}

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this
   list of conditions and the following disclaimer.

2. Redistributions in binary form must reproduce the above copyright notice,
   this list of conditions and the following disclaimer in the documentation
   and/or other materials provided with the distribution.

3. Neither the name of the copyright holder nor the names of its
   contributors may be used to endorse or promote products derived from
   this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE
FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
"#,
    ),
    (
        "0BSD",
        r#"BSD Zero Clause License

Copyright (c) {{year}} {{holder}}

Permission to use, copy, modify, and/or distribute this software for any
purpose with or without fee is hereby granted.

THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES WITH
REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF MERCHANTABILITY
AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR ANY SPECIAL, DIRECT,
INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES WHATSOEVER RESULTING FROM
LOSS OF USE, DATA OR PROFITS, WHETHER IN AN ACTION OF CONTRACT, NEGLIGENCE OR
OTHER TORTIOUS ACTION, ARISING OUT OF OR IN CONNECTION WITH THE USE OR
PERFORMANCE OF THIS SOFTWARE.
"#,
    ),
    (
        "Unlicense",
        r#"This is free and unencumbered software released into the public domain.

Anyone is free to copy, modify, publish, use, compile, sell, or
distribute this software, either in source code form or as a compiled
binary, for any purpose, commercial or non-commercial, and by any
means.

In jurisdictions that recognize copyright laws, the author or authors
of this software dedicate any and all copyright interest in the
software to the public domain. We make this dedication for the benefit
of the public at large and to the detriment of our heirs and
successors. We intend this dedication to be an overt act of
relinquishment in perpetuity of all present and future rights to this
software under copyright law.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.
IN NO EVENT SHALL THE AUTHORS BE LIABLE FOR ANY CLAIM, DAMAGES OR
OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE,
ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR
OTHER DEALINGS IN THE SOFTWARE.

For more information, please refer to <https://unlicense.org>
"#,
    ),
];

/// The template catalogue (TS `initTemplates`): `.gitignore` sets by name, licence texts by SPDX
/// id (with `{{year}}` and `{{holder}}` placeholders), and the README of a new repository. Both
/// lists keep the catalogue order.
#[derive(Debug, Clone, Copy, Default)]
pub struct InitTemplates;

/// The catalogue (TS `initTemplates`).
pub const INIT_TEMPLATES: InitTemplates = InitTemplates;

impl InitTemplates {
    /// The `.gitignore` sets as `(name, text)`, in catalogue order.
    pub fn gitignore(&self) -> &'static [(&'static str, &'static str)] {
        &GITIGNORE_ENTRIES
    }

    /// The `.gitignore` set `name`.
    pub fn gitignore_text(&self, name: &str) -> Option<&'static str> {
        GITIGNORE_ENTRIES
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, t)| *t)
    }

    /// The licences as `(SPDX id, text)`, in catalogue order.
    pub fn licences(&self) -> &'static [(&'static str, &'static str)] {
        &LICENCE_ENTRIES
    }

    /// The licence text of `id`.
    pub fn licence_text(&self, id: &str) -> Option<&'static str> {
        LICENCE_ENTRIES
            .iter()
            .find(|(n, _)| *n == id)
            .map(|(_, t)| *t)
    }

    /// The README of a new repository titled `name` (line breaks flattened; `New project` for
    /// a blank name).
    pub fn readme(&self, name: &str) -> String {
        format!("# {}\n", heading_text(name))
    }
}

/// Removes the line breaks that would break a Markdown heading line.
fn heading_text(name: &str) -> String {
    let flat = flatten_breaks(name);
    let flat = crate::support::js_trim(&flat);
    if flat.is_empty() {
        "New project".to_owned()
    } else {
        flat.to_owned()
    }
}

/// Replaces each run of CR/LF characters with one space (TS `replace(/[\r\n]+/g, ' ')`).
fn flatten_breaks(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_break = false;
    for c in s.chars() {
        if c == '\r' || c == '\n' {
            if !in_break {
                out.push(' ');
            }
            in_break = true;
        } else {
            out.push(c);
            in_break = false;
        }
    }
    out
}

/// A licence text with its placeholders filled (`{{year}}`, `{{holder}}`; line breaks in the
/// holder are flattened, everything else is literal text).
pub fn render_licence(text: &str, year: i64, holder: &str) -> String {
    let holder = flatten_breaks(holder);
    text.replace("{{year}}", &year.to_string())
        .replace("{{holder}}", &holder)
}

/// The `.gitignore` of several sets, each under a `# --- <name> ---` header.
pub fn render_gitignore(names: &[&str]) -> String {
    names
        .iter()
        .map(|n| {
            format!(
                "# --- {n} ---\n{}",
                INIT_TEMPLATES.gitignore_text(n).unwrap_or("")
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    // pure.test.ts: init templates
    #[test]
    fn every_gitignore_set_is_non_empty_newline_terminated_and_free_of_cr() {
        assert!(INIT_TEMPLATES.gitignore().len() >= 15);
        for (name, text) in INIT_TEMPLATES.gitignore() {
            assert!(!text.trim().is_empty(), "{name}");
            assert!(text.ends_with('\n'), "{name}");
            assert!(!text.contains('\r'), "{name}");
        }
    }

    #[test]
    fn every_licence_has_the_placeholders_it_needs_and_renders_them() {
        let ids: Vec<&str> = INIT_TEMPLATES.licences().iter().map(|(i, _)| *i).collect();
        assert_eq!(
            ids,
            [
                "MIT",
                "ISC",
                "BSD-2-Clause",
                "BSD-3-Clause",
                "0BSD",
                "Unlicense"
            ]
        );
        for (id, text) in INIT_TEMPLATES.licences() {
            let rendered = render_licence(text, 2026, "Ada");
            assert!(!rendered.contains("{{"), "{id}");
            if *id != "Unlicense" {
                assert!(text.contains("{{year}}"), "{id}");
                assert!(rendered.contains("2026"), "{id}");
                assert!(rendered.contains("Ada"), "{id}");
            }
            assert!(rendered.ends_with('\n'), "{id}");
        }
        // Replacement patterns in a holder are literal text; line breaks are flattened.
        assert_eq!(
            render_licence("(c) {{year}} {{holder}}\n", 2026, "A $& B $' C\nD"),
            "(c) 2026 A $& B $' C D\n"
        );
        assert!(
            INIT_TEMPLATES
                .licence_text("BSD-3-Clause")
                .unwrap()
                .contains("3. Neither the name")
        );
        assert!(
            !INIT_TEMPLATES
                .licence_text("BSD-2-Clause")
                .unwrap()
                .contains("3. Neither the name")
        );
    }

    #[test]
    fn renders_combined_gitignores_and_readmes() {
        let combined = render_gitignore(&["macOS", "Linux"]);
        assert!(combined.starts_with("# --- macOS ---\n.DS_Store"));
        assert!(combined.contains("\n# --- Linux ---\n"));
        assert_eq!(INIT_TEMPLATES.readme("My Project"), "# My Project\n");
        assert_eq!(INIT_TEMPLATES.readme("multi\nline"), "# multi line\n");
        assert_eq!(INIT_TEMPLATES.readme("  "), "# New project\n");
    }
}
