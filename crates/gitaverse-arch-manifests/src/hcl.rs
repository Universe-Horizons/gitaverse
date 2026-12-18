//! A tolerant block scanner for Terraform's `*.tf` files (HCL): blocks with their labels,
//! nested blocks and attributes, each with its lines. Quoted strings (with `${ ... }`
//! interpolations, which may hold strings and braces of their own), comments (`#`, `//`,
//! `/* */`) and heredocs (`<<EOF`, `<<-EOF`) are read as what they are, so a brace inside one
//! never opens or closes a block.
//!
//! An attribute's value is kept only when it is a literal: one quoted string without an
//! interpolation, or a bare word or number. Anything else (a reference, a function call, a
//! list) is not kept. The scanner never fails: what it cannot read it passes over.

/// Deeper nesting than this is passed over unread.
const MAX_DEPTH: usize = 32;

/// A block: `resource "aws_s3_bucket" "assets" { ... }`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Block {
    /// Its type (`resource`, `provider`, `module`, `terraform`, `backend`).
    pub(crate) kind: String,
    /// Its labels, in order.
    pub(crate) labels: Vec<String>,
    /// Its attributes, in order.
    pub(crate) attributes: Vec<Attribute>,
    /// Its nested blocks, in order.
    pub(crate) blocks: Vec<Block>,
    /// The line of its type.
    pub(crate) first: u32,
    /// The line of its closing brace (the last line read when it is not closed).
    pub(crate) last: u32,
}

/// An attribute: `region = "eu-west-1"`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Attribute {
    /// Its name.
    pub(crate) name: String,
    /// Its value when it is a literal.
    pub(crate) literal: Option<String>,
    /// The line of its name.
    pub(crate) line: u32,
}

impl Block {
    /// The first label (`""` when there is none).
    pub(crate) fn label(&self, index: usize) -> &str {
        self.labels.get(index).map_or("", String::as_str)
    }

    /// The literal value of the attribute `name`.
    pub(crate) fn literal(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|a| a.name == name)
            .and_then(|a| a.literal.as_deref())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    /// A word or a number.
    Word(String),
    /// A quoted string: its text, and whether it holds no interpolation.
    Str {
        text: String,
        literal: bool,
    },
    /// A heredoc.
    Heredoc,
    Open(u8),
    Close(u8),
    Equals,
    Newline,
    Other,
}

#[derive(Debug, Clone)]
struct Token {
    tok: Tok,
    line: u32,
}

/// The top-level blocks of `text`.
pub(crate) fn scan(text: &str) -> Vec<Block> {
    let tokens = tokenize(text);
    let mut parser = Parser { tokens, pos: 0 };
    parser.body(0, false).1
}

struct Lexer<'t> {
    text: &'t str,
    bytes: &'t [u8],
    pos: usize,
    line: u32,
    /// The markers of the heredocs opened on the current line: the lexer reads their bodies when
    /// it reaches the end of the line.
    pending_heredocs: Vec<String>,
}

fn tokenize(text: &str) -> Vec<Token> {
    let mut lexer = Lexer {
        text,
        bytes: text.as_bytes(),
        pos: 0,
        line: 1,
        pending_heredocs: Vec::new(),
    };
    let mut out = Vec::new();
    while let Some(&b) = lexer.bytes.get(lexer.pos) {
        let line = lexer.line;
        let start = lexer.pos;
        let tok =
            match b {
                b'\n' => {
                    lexer.pos += 1;
                    lexer.line += 1;
                    lexer.heredoc_bodies();
                    Some(Tok::Newline)
                }
                b'#' => {
                    lexer.skip_to_line_end();
                    None
                }
                b'/' if lexer.peek(1) == Some(b'/') => {
                    lexer.skip_to_line_end();
                    None
                }
                b'/' if lexer.peek(1) == Some(b'*') => {
                    lexer.block_comment();
                    None
                }
                b'"' => {
                    lexer.pos += 1;
                    Some(lexer.string())
                }
                b'<' if lexer.peek(1) == Some(b'<') && lexer.heredoc_marker() => Some(Tok::Heredoc),
                b'{' | b'[' | b'(' => {
                    lexer.pos += 1;
                    Some(Tok::Open(b))
                }
                b'}' | b']' | b')' => {
                    lexer.pos += 1;
                    Some(Tok::Close(b))
                }
                b'=' => {
                    // `==` and `=>` are operators of an expression, not an assignment.
                    let operator = matches!(lexer.peek(1), Some(b'=' | b'>'));
                    lexer.pos += if operator { 2 } else { 1 };
                    Some(if operator { Tok::Other } else { Tok::Equals })
                }
                _ if b.is_ascii_alphanumeric() || b == b'_' => {
                    while lexer.bytes.get(lexer.pos).is_some_and(|c| {
                        c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.')
                    }) {
                        lexer.pos += 1;
                    }
                    Some(Tok::Word(
                        lexer.text.get(start..lexer.pos).unwrap_or("").to_owned(),
                    ))
                }
                _ if b.is_ascii_whitespace() => {
                    lexer.pos += 1;
                    None
                }
                _ => {
                    lexer.pos += 1;
                    // Skip the rest of a UTF-8 sequence.
                    while lexer.bytes.get(lexer.pos).is_some_and(|c| c & 0xC0 == 0x80) {
                        lexer.pos += 1;
                    }
                    // `!=`, `<=` and `>=` are one operator.
                    if lexer.peek(0) == Some(b'=') {
                        lexer.pos += 1;
                    }
                    Some(Tok::Other)
                }
            };
        if let Some(tok) = tok {
            out.push(Token { tok, line });
        }
    }
    out
}

impl Lexer<'_> {
    fn peek(&self, offset: isize) -> Option<u8> {
        self.pos
            .checked_add_signed(offset)
            .and_then(|i| self.bytes.get(i))
            .copied()
    }

    fn skip_to_line_end(&mut self) {
        while self.bytes.get(self.pos).is_some_and(|c| *c != b'\n') {
            self.pos += 1;
        }
    }

    fn block_comment(&mut self) {
        self.pos += 2;
        while let Some(&c) = self.bytes.get(self.pos) {
            if c == b'*' && self.peek(1) == Some(b'/') {
                self.pos += 2;
                return;
            }
            if c == b'\n' {
                self.line += 1;
            }
            self.pos += 1;
        }
    }

    /// A quoted string from after its opening quote to after its closing one (or the end of the
    /// line: a string never spans lines outside an interpolation).
    fn string(&mut self) -> Tok {
        let mut text = String::new();
        let mut literal = true;
        let mut run = self.pos;
        while let Some(&c) = self.bytes.get(self.pos) {
            match c {
                b'"' => {
                    text.push_str(self.text.get(run..self.pos).unwrap_or(""));
                    self.pos += 1;
                    return Tok::Str { text, literal };
                }
                b'\n' => break,
                b'\\' => {
                    text.push_str(self.text.get(run..self.pos).unwrap_or(""));
                    self.pos += 1;
                    if let Some(&e) = self.bytes.get(self.pos) {
                        if e == b'\n' {
                            break;
                        }
                        match e {
                            b'n' => text.push('\n'),
                            b't' => text.push('\t'),
                            b'"' | b'\\' => text.push(char::from(e)),
                            _ => literal = false,
                        }
                        self.pos += 1;
                    }
                    run = self.pos;
                }
                b'$' | b'%' if self.peek(1) == Some(c) && self.peek(2) == Some(b'{') => {
                    // `$${` and `%%{` are escapes for a literal `${` and `%{`.
                    text.push_str(self.text.get(run..self.pos).unwrap_or(""));
                    text.push(char::from(c));
                    self.pos += 2;
                    run = self.pos;
                }
                b'$' | b'%' if self.peek(1) == Some(b'{') => {
                    literal = false;
                    self.pos += 2;
                    self.template(0);
                    run = self.pos;
                }
                _ => self.pos += 1,
            }
        }
        text.push_str(self.text.get(run..self.pos).unwrap_or(""));
        Tok::Str {
            text,
            literal: false,
        }
    }

    /// An interpolation from after its `${` to after its closing brace: braces and strings of
    /// its own are read, and so are new lines.
    fn template(&mut self, depth: usize) {
        let mut braces = 1usize;
        while let Some(&c) = self.bytes.get(self.pos) {
            self.pos += 1;
            match c {
                b'{' => braces += 1,
                b'}' => {
                    braces -= 1;
                    if braces == 0 {
                        return;
                    }
                }
                b'\n' => self.line += 1,
                b'"' if depth < MAX_DEPTH => {
                    let _ = self.string_in_template(depth + 1);
                }
                _ => {}
            }
        }
    }

    /// A string inside an interpolation: like [`Self::string`], reading nested interpolations.
    fn string_in_template(&mut self, depth: usize) -> bool {
        while let Some(&c) = self.bytes.get(self.pos) {
            self.pos += 1;
            match c {
                b'"' => return true,
                b'\\' => self.pos += 1,
                b'\n' => {
                    self.line += 1;
                    return false;
                }
                b'$' | b'%' if self.bytes.get(self.pos) == Some(&b'{') => {
                    self.pos += 1;
                    self.template(depth);
                }
                _ => {}
            }
        }
        false
    }

    /// A heredoc marker (`<<EOF`, `<<-EOF`) at the position: records it and moves past it. The
    /// body is read at the end of the line.
    fn heredoc_marker(&mut self) -> bool {
        let mut i = self.pos + 2;
        if self.bytes.get(i) == Some(&b'-') {
            i += 1;
        }
        let start = i;
        while self
            .bytes
            .get(i)
            .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
        {
            i += 1;
        }
        let Some(marker) = self.text.get(start..i).filter(|m| !m.is_empty()) else {
            return false;
        };
        self.pending_heredocs.push(marker.to_owned());
        self.pos = i;
        true
    }

    /// The bodies of the heredocs opened on the line just ended: every line to the one that
    /// holds only the marker.
    fn heredoc_bodies(&mut self) {
        for marker in std::mem::take(&mut self.pending_heredocs) {
            let rest = self.text.get(self.pos..).unwrap_or("");
            let mut consumed = 0usize;
            let mut closed = false;
            for line in rest.split('\n') {
                consumed += line.len() + 1;
                self.line += 1;
                if line.trim() == marker {
                    closed = true;
                    break;
                }
            }
            if closed {
                // The marker's line ends at its new line, which the lexer reads as a token.
                consumed = consumed.saturating_sub(1);
                self.line -= 1;
            } else {
                self.line = self.line.saturating_sub(1);
            }
            self.pos = (self.pos + consumed).min(self.bytes.len());
        }
    }
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self, offset: usize) -> Option<&Tok> {
        self.tokens.get(self.pos + offset).map(|t| &t.tok)
    }

    fn line(&self) -> u32 {
        self.tokens
            .get(self.pos)
            .or_else(|| self.tokens.last())
            .map_or(1, |t| t.line)
    }

    /// A body: attributes and blocks to its closing brace (when `closed`) or the end. Returns
    /// the attributes, the blocks and the line it ends on.
    fn body(&mut self, depth: usize, closed: bool) -> (Vec<Attribute>, Vec<Block>, u32) {
        let mut attributes = Vec::new();
        let mut blocks = Vec::new();
        while let Some(tok) = self.peek(0).cloned() {
            match tok {
                Tok::Close(b'}') if closed => {
                    let line = self.line();
                    self.pos += 1;
                    return (attributes, blocks, line);
                }
                Tok::Word(name) => {
                    let line = self.line();
                    if self.peek(1) == Some(&Tok::Equals) {
                        self.pos += 2;
                        let literal = self.expression();
                        attributes.push(Attribute {
                            name,
                            literal,
                            line,
                        });
                    } else if let Some(block) = self.block(name, line, depth) {
                        blocks.push(block);
                    }
                }
                _ => self.pos += 1,
            }
        }
        let line = self.tokens.last().map_or(1, |t| t.line);
        (attributes, blocks, line)
    }

    /// A block whose type was just seen: labels, then `{`. Anything else is passed over to the
    /// end of the line.
    fn block(&mut self, kind: String, first: u32, depth: usize) -> Option<Block> {
        self.pos += 1;
        let mut labels = Vec::new();
        loop {
            match self.peek(0) {
                Some(Tok::Str { text, .. }) => labels.push(text.clone()),
                Some(Tok::Word(word)) => labels.push(word.clone()),
                Some(Tok::Open(b'{')) => {
                    self.pos += 1;
                    break;
                }
                _ => return None,
            }
            self.pos += 1;
        }
        if depth >= MAX_DEPTH {
            self.skip_balanced();
            return None;
        }
        let (attributes, blocks, last) = self.body(depth + 1, true);
        Some(Block {
            kind,
            labels,
            attributes,
            blocks,
            first,
            last,
        })
    }

    /// Past the rest of a block whose `{` was read, without reading it.
    fn skip_balanced(&mut self) {
        let mut open = 1usize;
        while let Some(tok) = self.peek(0) {
            match tok {
                Tok::Open(_) => open += 1,
                Tok::Close(_) => open = open.saturating_sub(1),
                _ => {}
            }
            self.pos += 1;
            if open == 0 {
                return;
            }
        }
    }

    /// An attribute's value, to the end of its line outside brackets (a closing brace of the
    /// body ends it too, unread). Its text when it is a literal.
    fn expression(&mut self) -> Option<String> {
        let mut open = 0usize;
        let mut parts: Vec<Tok> = Vec::new();
        while let Some(tok) = self.peek(0) {
            match tok {
                Tok::Newline | Tok::Close(_) if open == 0 => break,
                Tok::Open(_) => open += 1,
                Tok::Close(_) => open -= 1,
                _ => {}
            }
            if !matches!(tok, Tok::Newline) {
                parts.push(tok.clone());
            }
            self.pos += 1;
        }
        match parts.as_slice() {
            [
                Tok::Str {
                    text,
                    literal: true,
                },
            ] => Some(text.clone()),
            [Tok::Word(word)] if !word.contains('.') || word.parse::<f64>().is_ok() => {
                Some(word.clone())
            }
            _ => None,
        }
    }
}

#[cfg(test)]
#[path = "hcl_tests.rs"]
mod tests;
