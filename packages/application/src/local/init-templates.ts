/**
 * The template catalogue of `InitService` (F-028): `.gitignore` sets, licence texts and the
 * README. Licences use `{{year}}` and `{{holder}}` placeholders. Round 1 ships the short
 * permissive licences whose full text is included here verbatim (SPDX ids); long licences
 * (Apache-2.0, GPL, MPL) are a later addition to the catalogue.
 */

const gitignoreEntries: readonly (readonly [string, string])[] = [
  [
    'Node',
    `# Logs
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
`,
  ],
  [
    'Python',
    `# Byte-compiled files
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
`,
  ],
  [
    'Java',
    `# Compiled classes and archives
*.class
*.jar
*.war
*.ear
*.nar
hs_err_pid*
replay_pid*

# Logs
*.log
`,
  ],
  [
    'Gradle',
    `.gradle/
build/
!gradle/wrapper/gradle-wrapper.jar
`,
  ],
  [
    'Maven',
    `target/
pom.xml.tag
pom.xml.releaseBackup
pom.xml.versionsBackup
release.properties
`,
  ],
  [
    'Go',
    `# Binaries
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
`,
  ],
  [
    'Rust',
    `/target/
**/*.rs.bk
*.pdb
`,
  ],
  [
    'C',
    `# Objects and libraries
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
`,
  ],
  [
    'C++',
    `# Objects and libraries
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
`,
  ],
  [
    'VisualStudio',
    `# Build results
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
`,
  ],
  [
    'Ruby',
    `*.gem
.bundle/
vendor/bundle/
coverage/
log/
tmp/
.byebug_history
`,
  ],
  [
    'macOS',
    `.DS_Store
.AppleDouble
.LSOverride
._*
.Spotlight-V100
.Trashes
`,
  ],
  [
    'Windows',
    `Thumbs.db
ehthumbs.db
Desktop.ini
$RECYCLE.BIN/
*.lnk
`,
  ],
  [
    'Linux',
    `*~
.fuse_hidden*
.directory
.Trash-*
.nfs*
`,
  ],
  [
    'JetBrains',
    `.idea/
*.iml
*.ipr
*.iws
out/
`,
  ],
  [
    'VisualStudioCode',
    `.vscode/*
!.vscode/settings.json
!.vscode/tasks.json
!.vscode/launch.json
!.vscode/extensions.json
*.code-workspace
`,
  ],
];

const bsdDisclaimer = `THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE
FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
`;

const bsdClauses12 = `Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this
   list of conditions and the following disclaimer.

2. Redistributions in binary form must reproduce the above copyright notice,
   this list of conditions and the following disclaimer in the documentation
   and/or other materials provided with the distribution.
`;

const licenceEntries: readonly (readonly [string, string])[] = [
  [
    'MIT',
    `MIT License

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
`,
  ],
  [
    'ISC',
    `ISC License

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
`,
  ],
  [
    'BSD-2-Clause',
    `BSD 2-Clause License

Copyright (c) {{year}}, {{holder}}

${bsdClauses12}
${bsdDisclaimer}`,
  ],
  [
    'BSD-3-Clause',
    `BSD 3-Clause License

Copyright (c) {{year}}, {{holder}}

${bsdClauses12}
3. Neither the name of the copyright holder nor the names of its
   contributors may be used to endorse or promote products derived from
   this software without specific prior written permission.

${bsdDisclaimer}`,
  ],
  [
    '0BSD',
    `BSD Zero Clause License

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
`,
  ],
  [
    'Unlicense',
    `This is free and unencumbered software released into the public domain.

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
`,
  ],
];

/** Removes `#`-led characters that would break a Markdown heading line. */
function headingText(name: string): string {
  const flat = name.replace(/[\r\n]+/g, ' ').trim();
  return flat === '' ? 'New project' : flat;
}

/**
 * The template catalogue: `.gitignore` sets by name, licence texts by SPDX id (with `{{year}}`
 * and `{{holder}}` placeholders), and the README of a new repository.
 */
export const initTemplates: {
  readonly gitignore: ReadonlyMap<string, string>;
  readonly licences: ReadonlyMap<string, string>;
  readme(name: string): string;
} = Object.freeze({
  gitignore: new Map(gitignoreEntries),
  licences: new Map(licenceEntries),
  readme: (name: string): string => `# ${headingText(name)}\n`,
});

/** A licence text with its placeholders filled. */
export function renderLicence(
  text: string,
  values: { readonly year: number; readonly holder: string },
): string {
  // Replacer functions: `$&`, `$'` and the like in a holder name are literal text.
  const holder = values.holder.replace(/[\r\n]+/g, ' ');
  return text
    .replace(/\{\{year\}\}/g, () => String(values.year))
    .replace(/\{\{holder\}\}/g, () => holder);
}

/** The `.gitignore` of several sets, each under a `# --- <name> ---` header. */
export function renderGitignore(names: readonly string[]): string {
  return names.map((n) => `# --- ${n} ---\n${initTemplates.gitignore.get(n) ?? ''}`).join('\n');
}
