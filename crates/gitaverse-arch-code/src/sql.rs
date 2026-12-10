//! SQL migrations: a tolerant statement scanner (strings, quoted identifiers, line and block
//! comments, dollar quoting) that applies each migrations directory's files in path order and
//! keeps the tables that remain.
//!
//! Understood: `CREATE TABLE` (columns, `PRIMARY KEY`, `UNIQUE`, `NOT NULL`, inline and
//! table-level `REFERENCES`), `ALTER TABLE` (`ADD COLUMN`, `ADD CONSTRAINT … PRIMARY KEY`,
//! `UNIQUE` or `FOREIGN KEY`, `DROP COLUMN`, `RENAME`, `ALTER COLUMN … SET` or `DROP NOT NULL`
//! and `TYPE`) and `DROP TABLE`. Anything else is skipped. A `schema.sql` outside a migrations
//! directory is a schema of its own. Migrations beside a Prisma schema are skipped: the schema is
//! the source.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use gitaverse_arch_model::{Confidence, EntityFact, EntitySource, Evidence, FieldFact};

use crate::text::{Lines, dir_of, evidence, file_name};

/// A token of SQL text.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    /// A word: a keyword or an unquoted identifier.
    Word,
    /// A quoted identifier, with its contents.
    Quoted(String),
    /// A string or dollar-quoted literal.
    Str,
    /// A number.
    Num,
    /// One punctuation byte.
    Punct(u8),
}

#[derive(Debug, Clone)]
struct Token {
    tok: Tok,
    start: usize,
    end: usize,
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80
}

/// The tokens of `text`; comments are dropped.
fn tokenize(text: &str) -> Vec<Token> {
    let src = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(&b) = src.get(i) {
        let next = src.get(i + 1).copied();
        let start = i;
        match b {
            _ if b.is_ascii_whitespace() => i += 1,
            b'-' if next == Some(b'-') => {
                i = src
                    .get(i..)
                    .and_then(|r| r.iter().position(|&c| c == b'\n'))
                    .map_or(src.len(), |p| i + p);
            }
            b'/' if next == Some(b'*') => {
                let mut depth = 0usize;
                while let Some(&c) = src.get(i) {
                    let n = src.get(i + 1).copied();
                    if c == b'/' && n == Some(b'*') {
                        depth += 1;
                        i += 2;
                    } else if c == b'*' && n == Some(b'/') {
                        depth = depth.saturating_sub(1);
                        i += 2;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
            }
            b'\'' => {
                let backslash = start > 0
                    && src.get(start - 1).is_some_and(|&p| p == b'E' || p == b'e')
                    && !src
                        .get(start.wrapping_sub(2))
                        .copied()
                        .is_some_and(is_word_byte);
                i = quoted_end(src, i + 1, b'\'', backslash);
                out.push(Token {
                    tok: Tok::Str,
                    start,
                    end: i,
                });
            }
            b'"' | b'`' => {
                i = quoted_end(src, i + 1, b, false);
                let inner = text
                    .get(start + 1..i.saturating_sub(1).max(start + 1))
                    .unwrap_or("");
                let (doubled, single) = if b == b'"' {
                    ("\"\"", "\"")
                } else {
                    ("``", "`")
                };
                out.push(Token {
                    tok: Tok::Quoted(inner.replace(doubled, single)),
                    start,
                    end: i,
                });
            }
            b'$' => {
                if let Some(end) = dollar_quote_end(src, i) {
                    out.push(Token {
                        tok: Tok::Str,
                        start,
                        end,
                    });
                    i = end;
                } else {
                    i += 1;
                    while src.get(i).copied().is_some_and(is_word_byte) {
                        i += 1;
                    }
                    out.push(Token {
                        tok: Tok::Word,
                        start,
                        end: i,
                    });
                }
            }
            b'0'..=b'9' => {
                while src
                    .get(i)
                    .copied()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'_')
                {
                    i += 1;
                }
                out.push(Token {
                    tok: Tok::Num,
                    start,
                    end: i,
                });
            }
            _ if is_word_byte(b) => {
                while src.get(i).copied().is_some_and(is_word_byte) {
                    i += 1;
                }
                out.push(Token {
                    tok: Tok::Word,
                    start,
                    end: i,
                });
            }
            _ => {
                i += 1;
                out.push(Token {
                    tok: Tok::Punct(b),
                    start,
                    end: i,
                });
            }
        }
    }
    out
}

/// The end (exclusive) of a quoted text whose contents start at `from`; a doubled quote is an
/// escaped one, and so is a backslashed one when `backslash`.
fn quoted_end(src: &[u8], from: usize, quote: u8, backslash: bool) -> usize {
    let mut i = from;
    while let Some(&c) = src.get(i) {
        if backslash && c == b'\\' {
            i += 2;
        } else if c == quote {
            if src.get(i + 1) == Some(&quote) {
                i += 2;
            } else {
                return i + 1;
            }
        } else {
            i += 1;
        }
    }
    src.len()
}

/// The end (exclusive) of a dollar-quoted literal starting at `i` (`$$` or `$tag$`), or `None`
/// when the `$` starts a parameter or a word.
fn dollar_quote_end(src: &[u8], i: usize) -> Option<usize> {
    let mut j = i + 1;
    if src.get(j).is_some_and(u8::is_ascii_digit) {
        return None;
    }
    while src
        .get(j)
        .is_some_and(|&c| c.is_ascii_alphanumeric() || c == b'_')
    {
        j += 1;
    }
    if src.get(j) != Some(&b'$') {
        return None;
    }
    let tag = src.get(i..=j)?;
    let body = j + 1;
    let rest = src.get(body..)?;
    let close = rest.windows(tag.len()).position(|w| w == tag);
    Some(close.map_or(src.len(), |p| body + p + tag.len()))
}

/// The statements of a token list: split at every `;` (strings and dollar-quoted bodies are
/// single tokens, so a `;` token always ends a statement, even after an unclosed parenthesis).
fn statements(tokens: &[Token]) -> Vec<&[Token]> {
    tokens
        .split(|t| t.tok == Tok::Punct(b';'))
        .filter(|s| !s.is_empty())
        .collect()
}

/// A cursor over a statement's tokens.
struct Cur<'a> {
    text: &'a str,
    toks: &'a [Token],
    i: usize,
}

impl<'a> Cur<'a> {
    fn new(text: &'a str, toks: &'a [Token]) -> Self {
        Self { text, toks, i: 0 }
    }

    fn peek(&self) -> Option<&'a Token> {
        self.toks.get(self.i)
    }

    fn word_at(&self, k: usize) -> Option<&'a str> {
        let t = self.toks.get(k)?;
        (t.tok == Tok::Word).then(|| self.text.get(t.start..t.end))?
    }

    fn is_kw(&self, kw: &str) -> bool {
        self.word_at(self.i)
            .is_some_and(|w| w.eq_ignore_ascii_case(kw))
    }

    fn is_any(&self, kws: &[&str]) -> bool {
        kws.iter().any(|k| self.is_kw(k))
    }

    fn eat(&mut self, kw: &str) -> bool {
        let hit = self.is_kw(kw);
        if hit {
            self.i += 1;
        }
        hit
    }

    /// Eats every keyword of `kws` in order, or nothing.
    fn eat_seq(&mut self, kws: &[&str]) -> bool {
        let ok = kws.iter().enumerate().all(|(n, k)| {
            self.word_at(self.i + n)
                .is_some_and(|w| w.eq_ignore_ascii_case(k))
        });
        if ok {
            self.i += kws.len();
        }
        ok
    }

    fn eat_punct(&mut self, p: u8) -> bool {
        let hit = self.peek().is_some_and(|t| t.tok == Tok::Punct(p));
        if hit {
            self.i += 1;
        }
        hit
    }

    fn done(&self) -> bool {
        self.i >= self.toks.len()
    }

    /// An identifier, qualified or not (`public.users` gives `users`): `(name, offset)`.
    fn ident(&mut self) -> Option<(String, usize)> {
        let mut last = None;
        loop {
            let t = self.peek()?;
            let name = match &t.tok {
                Tok::Word => self.text.get(t.start..t.end)?.to_owned(),
                Tok::Quoted(s) => s.clone(),
                _ => return last,
            };
            self.i += 1;
            last = Some((name, t.start));
            if !self.eat_punct(b'.') {
                return last;
            }
        }
    }

    /// Skips a balanced `( … )` when the cursor is on `(`.
    fn skip_parens(&mut self) {
        if !self.peek().is_some_and(|t| t.tok == Tok::Punct(b'(')) {
            return;
        }
        let mut depth = 0i32;
        while let Some(t) = self.peek() {
            self.i += 1;
            match t.tok {
                Tok::Punct(b'(') => depth += 1,
                Tok::Punct(b')') => {
                    depth -= 1;
                    if depth <= 0 {
                        return;
                    }
                }
                _ => {}
            }
        }
    }

    /// The identifiers of a `( a, b )` list.
    fn ident_list(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        if !self.eat_punct(b'(') {
            return out;
        }
        while let Some(t) = self.peek() {
            match &t.tok {
                Tok::Punct(b')') => {
                    self.i += 1;
                    break;
                }
                Tok::Punct(b'(') => self.skip_parens(),
                Tok::Word | Tok::Quoted(_) => {
                    if let Some((n, _)) = self.ident() {
                        out.push(n);
                    }
                    // `col ASC`, `col(10)`: skip to the next comma.
                    while let Some(t) = self.peek() {
                        match t.tok {
                            Tok::Punct(b',' | b')') => break,
                            Tok::Punct(b'(') => self.skip_parens(),
                            _ => self.i += 1,
                        }
                    }
                }
                _ => self.i += 1,
            }
        }
        out
    }

    /// The parts of the parenthesised list at the cursor, split at commas at depth 0.
    fn parts(&mut self) -> Vec<&'a [Token]> {
        let mut out = Vec::new();
        if !self.eat_punct(b'(') {
            return out;
        }
        let mut depth = 0i32;
        let mut start = self.i;
        while let Some(t) = self.peek() {
            match t.tok {
                Tok::Punct(b'(') => depth += 1,
                Tok::Punct(b')') if depth == 0 => {
                    if let Some(s) = self.toks.get(start..self.i) {
                        out.push(s);
                    }
                    self.i += 1;
                    return out;
                }
                Tok::Punct(b')') => depth -= 1,
                Tok::Punct(b',') if depth == 0 => {
                    if let Some(s) = self.toks.get(start..self.i) {
                        out.push(s);
                    }
                    start = self.i + 1;
                }
                _ => {}
            }
            self.i += 1;
        }
        if let Some(s) = self.toks.get(start..self.i).filter(|s| !s.is_empty()) {
            out.push(s);
        }
        out
    }
}

/// Words that end a column's type.
const COLUMN_CONSTRAINTS: [&str; 16] = [
    "CONSTRAINT",
    "NOT",
    "NULL",
    "PRIMARY",
    "UNIQUE",
    "REFERENCES",
    "DEFAULT",
    "CHECK",
    "GENERATED",
    "COLLATE",
    "AUTO_INCREMENT",
    "AUTOINCREMENT",
    "ON",
    "COMMENT",
    "IDENTITY",
    "AS",
];

/// Words that start a table constraint.
const TABLE_CONSTRAINTS: [&str; 10] = [
    "CONSTRAINT",
    "PRIMARY",
    "UNIQUE",
    "FOREIGN",
    "CHECK",
    "INDEX",
    "KEY",
    "EXCLUDE",
    "FULLTEXT",
    "SPATIAL",
];

/// A column, as the migrations leave it.
#[derive(Debug, Clone)]
struct Column {
    name: String,
    ty: String,
    primary: bool,
    unique: bool,
    not_null: bool,
    references: Option<(String, Option<String>)>,
    evidence: Evidence,
}

/// A table, as the migrations leave it.
#[derive(Debug, Clone)]
struct Table {
    name: String,
    columns: Vec<Column>,
    evidence: Evidence,
}

/// The tables of one schema, keyed by lower-case name.
#[derive(Debug, Default)]
struct Tables {
    tables: BTreeMap<String, Table>,
}

fn key(name: &str) -> String {
    name.to_ascii_lowercase()
}

/// One file being applied.
struct File<'a> {
    path: &'a str,
    text: &'a str,
    lines: Lines,
}

impl File<'_> {
    fn evidence(&self, from: usize, to: usize, matched: &str, detector: &str) -> Evidence {
        evidence(
            self.path,
            Some(self.lines.span(from, to)),
            matched,
            detector,
            Confidence::Heuristic,
        )
    }
}

impl Tables {
    fn apply(&mut self, file: &File<'_>) {
        let tokens = tokenize(file.text);
        for stmt in statements(&tokens) {
            let mut c = Cur::new(file.text, stmt);
            if c.eat("CREATE") {
                self.create(file, stmt, &mut c);
            } else if c.eat_seq(&["ALTER", "TABLE"]) {
                self.alter(file, &mut c);
            } else if c.eat_seq(&["DROP", "TABLE"]) {
                c.eat_seq(&["IF", "EXISTS"]);
                while let Some((name, _)) = c.ident() {
                    self.tables.remove(&key(&name));
                    if !c.eat_punct(b',') {
                        break;
                    }
                }
            }
        }
    }

    fn create(&mut self, file: &File<'_>, stmt: &[Token], c: &mut Cur<'_>) {
        c.eat_seq(&["OR", "REPLACE"]);
        // `GLOBAL` and `LOCAL` come before `TEMPORARY`.
        let _ = c.eat("GLOBAL") || c.eat("LOCAL");
        if c.is_any(&["TEMP", "TEMPORARY"]) {
            return;
        }
        c.eat("UNLOGGED");
        if !c.eat("TABLE") {
            return;
        }
        let if_not_exists = c.eat_seq(&["IF", "NOT", "EXISTS"]);
        let Some((name, _)) = c.ident() else {
            return;
        };
        if if_not_exists && self.tables.contains_key(&key(&name)) {
            return;
        }
        let from = stmt.first().map_or(0, |t| t.start);
        let to = stmt.last().map_or(from, |t| t.end);
        let mut table = Table {
            evidence: file.evidence(from, to, &format!("CREATE TABLE {name}"), "sql.table"),
            name: name.clone(),
            columns: Vec::new(),
        };
        for part in c.parts() {
            let mut p = Cur::new(file.text, part);
            if p.is_any(&TABLE_CONSTRAINTS) || p.is_kw("LIKE") {
                table_constraint(&mut table, &mut p);
            } else if let Some(col) = column(file, &mut p) {
                table.columns.push(col);
            }
        }
        self.tables.insert(key(&name), table);
    }

    fn alter(&mut self, file: &File<'_>, c: &mut Cur<'_>) {
        c.eat_seq(&["IF", "EXISTS"]);
        c.eat("ONLY");
        let Some((name, _)) = c.ident() else {
            return;
        };
        let mut k = key(&name);
        // The actions, split at commas at depth 0.
        let rest = c.toks.get(c.i..).unwrap_or_default();
        let mut actions: Vec<&[Token]> = Vec::new();
        let mut depth = 0i32;
        let mut start = 0;
        for (n, t) in rest.iter().enumerate() {
            match t.tok {
                Tok::Punct(b'(') => depth += 1,
                Tok::Punct(b')') => depth -= 1,
                Tok::Punct(b',') if depth == 0 => {
                    actions.push(rest.get(start..n).unwrap_or_default());
                    start = n + 1;
                }
                _ => {}
            }
        }
        actions.push(rest.get(start..).unwrap_or_default());
        for action in actions {
            let mut a = Cur::new(file.text, action);
            if a.eat_seq(&["RENAME", "TO"]) {
                if let Some((new_name, _)) = a.ident()
                    && let Some(mut t) = self.tables.remove(&k)
                {
                    t.name.clone_from(&new_name);
                    k = key(&new_name);
                    self.tables.insert(k.clone(), t);
                }
                continue;
            }
            let Some(table) = self.tables.get_mut(&k) else {
                return;
            };
            alter_action(file, table, &mut a);
        }
    }
}

fn alter_action(file: &File<'_>, table: &mut Table, a: &mut Cur<'_>) {
    if a.eat("ADD") {
        if a.is_any(&TABLE_CONSTRAINTS) {
            table_constraint(table, a);
            return;
        }
        a.eat("COLUMN");
        a.eat_seq(&["IF", "NOT", "EXISTS"]);
        if let Some(col) = column(file, a) {
            table.columns.retain(|c| key(&c.name) != key(&col.name));
            table.columns.push(col);
        }
    } else if a.eat("DROP") {
        if a.is_any(&["CONSTRAINT", "INDEX", "PRIMARY", "FOREIGN", "KEY", "CHECK"]) {
            return;
        }
        a.eat("COLUMN");
        a.eat_seq(&["IF", "EXISTS"]);
        if let Some((name, _)) = a.ident() {
            table.columns.retain(|c| key(&c.name) != key(&name));
        }
    } else if a.eat("RENAME") {
        a.eat("COLUMN");
        if let Some((old, _)) = a.ident()
            && a.eat("TO")
            && let Some((new, _)) = a.ident()
        {
            for c in table
                .columns
                .iter_mut()
                .filter(|c| key(&c.name) == key(&old))
            {
                c.name.clone_from(&new);
            }
        }
    } else if a.eat("ALTER") {
        a.eat("COLUMN");
        let Some((name, _)) = a.ident() else {
            return;
        };
        let Some(col) = table
            .columns
            .iter_mut()
            .find(|c| key(&c.name) == key(&name))
        else {
            return;
        };
        if a.eat_seq(&["SET", "NOT", "NULL"]) {
            col.not_null = true;
        } else if a.eat_seq(&["DROP", "NOT", "NULL"]) {
            col.not_null = false;
        } else if a.eat_seq(&["SET", "DATA", "TYPE"]) || a.eat("TYPE") {
            let from = a.peek().map(|t| t.start);
            let mut to = from;
            while let Some(t) = a.peek() {
                if a.is_any(&["USING", "COLLATE"]) {
                    break;
                }
                to = Some(t.end);
                a.i += 1;
            }
            if let (Some(f), Some(t)) = (from, to) {
                col.ty = squash(file.text.get(f..t).unwrap_or(""));
            }
        }
    }
}

/// A table constraint at the cursor (`CONSTRAINT x PRIMARY KEY (a)`, `UNIQUE (b)`,
/// `FOREIGN KEY (c) REFERENCES t (d)`).
fn table_constraint(table: &mut Table, p: &mut Cur<'_>) {
    if p.eat("CONSTRAINT") {
        p.ident();
    }
    if p.eat_seq(&["PRIMARY", "KEY"]) {
        for n in p.ident_list() {
            for c in table.columns.iter_mut().filter(|c| key(&c.name) == key(&n)) {
                c.primary = true;
            }
        }
    } else if p.eat("UNIQUE") {
        if !p.eat("KEY") {
            p.eat("INDEX");
        }
        if !p.peek().is_some_and(|t| t.tok == Tok::Punct(b'(')) {
            p.ident();
        }
        let cols = p.ident_list();
        if let [only] = cols.as_slice() {
            for c in table
                .columns
                .iter_mut()
                .filter(|c| key(&c.name) == key(only))
            {
                c.unique = true;
            }
        }
    } else if p.eat_seq(&["FOREIGN", "KEY"]) {
        if !p.peek().is_some_and(|t| t.tok == Tok::Punct(b'(')) {
            p.ident();
        }
        let cols = p.ident_list();
        if !p.eat("REFERENCES") {
            return;
        }
        let Some((target, _)) = p.ident() else {
            return;
        };
        let refs = p.ident_list();
        for (n, col) in cols.iter().enumerate() {
            let r = refs.get(n).cloned();
            for c in table
                .columns
                .iter_mut()
                .filter(|c| key(&c.name) == key(col))
            {
                c.references = Some((target.clone(), r.clone()));
            }
        }
    }
}

/// A column definition at the cursor.
fn column(file: &File<'_>, p: &mut Cur<'_>) -> Option<Column> {
    let (name, at) = p.ident()?;
    // The type: up to the first constraint word at depth 0.
    let mut ty_from = None;
    let mut ty_to = None;
    while let Some(t) = p.peek() {
        if p.is_any(&COLUMN_CONSTRAINTS) {
            break;
        }
        ty_from.get_or_insert(t.start);
        if t.tok == Tok::Punct(b'(') {
            let before = p.i;
            p.skip_parens();
            ty_to = p.toks.get(p.i.saturating_sub(1)).map(|t| t.end);
            if p.i == before {
                p.i += 1;
            }
        } else {
            ty_to = Some(t.end);
            p.i += 1;
        }
    }
    let ty = match (ty_from, ty_to) {
        (Some(f), Some(t)) => squash(file.text.get(f..t).unwrap_or("")),
        _ => String::new(),
    };
    let mut col = Column {
        evidence: file.evidence(at, at, &format!("{name} {ty}"), "sql.column"),
        name,
        ty,
        primary: false,
        unique: false,
        not_null: false,
        references: None,
    };
    while !p.done() {
        if p.eat_seq(&["NOT", "NULL"]) {
            col.not_null = true;
        } else if p.eat_seq(&["PRIMARY", "KEY"]) {
            col.primary = true;
        } else if p.eat("UNIQUE") {
            col.unique = true;
        } else if p.eat("REFERENCES") {
            if let Some((target, _)) = p.ident() {
                let refs = p.ident_list();
                col.references = Some((target, refs.into_iter().next()));
            }
        } else if p.peek().is_some_and(|t| t.tok == Tok::Punct(b'(')) {
            p.skip_parens();
        } else {
            p.i += 1;
        }
    }
    Some(col)
}

/// `text` with every run of whitespace made one space.
fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The migrations directory a path is under: its nearest ancestor named `migrations` or
/// `migrate`, with the path up to it.
pub(crate) fn migrations_dir(path: &str) -> Option<&str> {
    let dir = dir_of(path);
    let mut end = None;
    let mut offset = 0;
    for seg in dir.split('/') {
        offset += seg.len();
        if seg == "migrations" || seg == "migrate" {
            end = Some(offset);
        }
        offset += 1;
    }
    end.and_then(|e| dir.get(..e))
}

/// Whether the migrations directory `dir` belongs to a Prisma schema: a `.prisma` file in its
/// parent directory or in the parent's `schema/`, or Prisma's lock file in it.
fn beside_prisma(dir: &str, known: &BTreeSet<&str>) -> bool {
    let parent = dir_of(dir);
    let schema_dir = if parent.is_empty() {
        "schema".to_owned()
    } else {
        format!("{parent}/schema")
    };
    known.contains(format!("{dir}/migration_lock.toml").as_str())
        || known
            .iter()
            .any(|p| p.ends_with(".prisma") && (dir_of(p) == parent || dir_of(p) == schema_dir))
}

/// The entities of the SQL schemas among `files` (`(path, text)`); `known` holds every path of
/// the tree.
pub(crate) fn detect(
    files: &[(&str, &str)],
    known: &BTreeSet<&str>,
    entities: &mut Vec<EntityFact>,
) {
    // Groups: a migrations directory, or a schema file alone; files in path order.
    let mut groups: BTreeMap<(String, String), Vec<(&str, &str)>> = BTreeMap::new();
    for &(path, text) in files {
        if let Some(dir) = migrations_dir(path) {
            if beside_prisma(dir, known) {
                continue;
            }
            groups
                .entry((dir.to_owned(), dir.to_owned()))
                .or_default()
                .push((path, text));
        } else if file_name(path) == "schema.sql" {
            groups
                .entry((path.to_owned(), dir_of(path).to_owned()))
                .or_default()
                .push((path, text));
        }
    }
    for ((_, root), mut group) in groups {
        group.sort_by(|a, b| a.0.cmp(b.0));
        group.dedup_by(|a, b| a.0 == b.0);
        let mut tables = Tables::default();
        for (path, text) in group {
            tables.apply(&File {
                path,
                text,
                lines: Lines::new(text),
            });
        }
        entities.extend(tables.into_entities(&root));
    }
}

impl Tables {
    fn into_entities(self, root: &str) -> Vec<EntityFact> {
        // The primary key of each table, for references that name none.
        let keys: BTreeMap<String, (String, Option<String>)> = self
            .tables
            .iter()
            .map(|(k, t)| {
                let pk: Vec<&Column> = t.columns.iter().filter(|c| c.primary).collect();
                let single = match pk.as_slice() {
                    [only] => Some(only.name.clone()),
                    _ => None,
                };
                (k.clone(), (t.name.clone(), single))
            })
            .collect();
        self.tables
            .into_values()
            .map(|t| EntityFact {
                schema_root: Arc::from(root),
                source: EntitySource::Sql,
                name: Arc::from(t.name.as_str()),
                provider: None,
                fields: t
                    .columns
                    .into_iter()
                    .map(|c| {
                        let references = c.references.map(|(target, col)| {
                            let known = keys.get(&key(&target));
                            let entity = known.map_or(target.clone(), |(n, _)| n.clone());
                            let field = col
                                .or_else(|| known.and_then(|(_, pk)| pk.clone()))
                                .unwrap_or_else(|| "id".to_owned());
                            (Arc::from(entity.as_str()), Arc::from(field.as_str()))
                        });
                        FieldFact {
                            name: Arc::from(c.name.as_str()),
                            ty: Arc::from(c.ty.as_str()),
                            primary: c.primary,
                            unique: c.unique,
                            nullable: !c.not_null && !c.primary,
                            references,
                            evidence: c.evidence,
                        }
                    })
                    .collect(),
                evidence: t.evidence,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests;
