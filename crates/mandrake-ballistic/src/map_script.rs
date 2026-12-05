use std::fmt::{self, Write as _};

use mandrake_common::FourCC;

use mandrake_tag::map_action::{
    MapActionParameter, MapActionRecord, MeshMapActions, PARAMETER_TYPE_WIDTHS,
};

pub const MAP_ACTION_FLAG_INITIALLY_ACTIVE: u32 = 0x0001;
pub const MAP_ACTION_FLAG_ACTIVATES_ONLY_ONCE: u32 = 0x0002;
pub const MAP_ACTION_FLAG_NO_INITIAL_DELAY: u32 = 0x0004;
pub const MAP_ACTION_FLAG_ONLY_INITIAL_DELAY: u32 = 0x0008;
pub const MAP_ACTION_FLAG_IS_ACTIVE: u32 = 0x0010;
pub const MAP_ACTION_FLAG_SUCCEEDED: u32 = 0x0020;
pub const MAP_ACTION_FLAG_HAS_BEEN_ACTIVATED: u32 = 0x0040;
pub const MAP_ACTION_FLAG_WAS_JUST_ACTIVATED: u32 = 0x0080;

const FLAG_NAMES: &[(u32, &str)] = &[
    (MAP_ACTION_FLAG_INITIALLY_ACTIVE, "initially_active"),
    (MAP_ACTION_FLAG_ACTIVATES_ONLY_ONCE, "activates_only_once"),
    (MAP_ACTION_FLAG_NO_INITIAL_DELAY, "no_initial_delay"),
    (MAP_ACTION_FLAG_ONLY_INITIAL_DELAY, "only_initial_delay"),
    (MAP_ACTION_FLAG_IS_ACTIVE, "active"),
    (MAP_ACTION_FLAG_SUCCEEDED, "succeeded"),
    (MAP_ACTION_FLAG_HAS_BEEN_ACTIVATED, "has_been_activated"),
    (MAP_ACTION_FLAG_WAS_JUST_ACTIVATED, "was_just_activated"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptCompileError {
    pub line: usize,
    pub column: usize,
    pub message: String,
}

impl fmt::Display for ScriptCompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}:{}: {}", self.line, self.column, self.message)
    }
}

impl std::error::Error for ScriptCompileError {}

pub fn parameter_kind_keyword(kind: i16) -> Option<&'static str> {
    match kind {
        0 => Some("flag"),
        1 => Some("string"),
        2 => Some("monster"),
        3 => Some("action"),
        4 => Some("angle"),
        5 => Some("int"),
        6 => Some("distance"),
        7 => Some("field"),
        8 => Some("fixed"),
        9 => Some("prgr"),
        10 => Some("stli"),
        11 => Some("soun"),
        12 => Some("proj"),
        13 => Some("point2d"),
        14 => Some("rect2d"),
        15 => Some("object"),
        16 => Some("model"),
        17 => Some("sound_source"),
        18 => Some("point3d"),
        19 => Some("lpgr"),
        20 => Some("model_anim"),
        21 => Some("scenery"),
        22 => Some("scen_tag"),
        _ => None,
    }
}

fn parse_parameter_kind(keyword: &str) -> Option<i16> {
    match keyword {
        "flag" => Some(0),
        "string" | "char" => Some(1),
        "monster" => Some(2),
        "action" => Some(3),
        "angle" => Some(4),
        "int" | "integer" => Some(5),
        "distance" | "world_distance" => Some(6),
        "field" | "field_name" => Some(7),
        "fixed" => Some(8),
        "prgr" | "projectile_group" => Some(9),
        "stli" | "string_list" => Some(10),
        "soun" | "sound" => Some(11),
        "proj" | "projectile" => Some(12),
        "point2d" | "world_point2d" => Some(13),
        "rect2d" | "world_rectangle2d" => Some(14),
        "object" => Some(15),
        "model" => Some(16),
        "sound_source" => Some(17),
        "point3d" | "world_point3d" => Some(18),
        "lpgr" | "local_projectile_group" => Some(19),
        "model_anim" | "model_animation" => Some(20),
        "scenery" => Some(21),
        "scen_tag" | "scenery_tag" => Some(22),
        _ => None,
    }
}

fn format_deactivates(kind: i16) -> String {
    match kind {
        0 => "on_trigger".to_owned(),
        1 => "on_execution".to_owned(),
        2 => "on_success".to_owned(),
        3 => "never".to_owned(),
        4 => "on_failure".to_owned(),
        other => other.to_string(),
    }
}

fn format_flags(flags: u32) -> String {
    if flags == 0 {
        return "none".to_owned();
    }
    let mut parts = Vec::new();
    let mut remaining = flags;
    for &(bit, name) in FLAG_NAMES {
        if (remaining & bit) != 0 {
            parts.push(name.to_owned());
            remaining &= !bit;
        }
    }
    if remaining != 0 {
        parts.push(format!("{remaining:#x}"));
    }
    parts.join(", ")
}

fn is_simple_fourcc(bytes: [u8; 4]) -> bool {
    bytes
        .iter()
        .all(|&b| (0x20..=0x7e).contains(&b) && b != b'\'' && b != b'\\')
}

fn format_fourcc_u32(val: u32) -> String {
    if val == u32::MAX {
        return "none".to_owned();
    }
    let bytes = val.to_be_bytes();
    if is_simple_fourcc(bytes) {
        let s = std::str::from_utf8(&bytes).unwrap_or("????");
        format!("'{s}'")
    } else {
        format!("{val:#010x}")
    }
}

fn format_field_fourcc(fcc: FourCC) -> String {
    if is_simple_fourcc(fcc.0) {
        let s = std::str::from_utf8(&fcc.0).unwrap_or("????");
        format!("'{s}'")
    } else {
        format!("{:#010x}", u32::from_be_bytes(fcc.0))
    }
}

fn format_byte_string(values: &[i32]) -> String {
    let mut out = String::with_capacity(values.len() + 2);
    out.push('"');
    for &v in values {
        let b = v as u8;
        match b {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            0 => out.push_str("\\0"),
            0x20..=0x7e => out.push(b as char),
            other => {
                let _ = write!(out, "\\x{other:02x}");
            }
        }
    }
    out.push('"');
    out
}

fn extract_action_name_comment(action: &MapActionRecord) -> Option<String> {
    let param = action
        .parameters
        .iter()
        .find(|p| p.kind == 1 && p.name == FourCC(*b"name"))?;
    let bytes: Vec<u8> = param
        .values
        .iter()
        .map(|&v| v as u8)
        .take_while(|&b| b != 0)
        .collect();
    if bytes.is_empty() {
        return None;
    }
    let text = mandrake_common::mac_roman::decode(&bytes);
    let sanitized = text.replace(['\r', '\n'], " ");
    let trimmed = sanitized.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

pub fn decompile_map_actions(actions: &MeshMapActions) -> String {
    let mut out = String::new();
    for (idx, action) in actions.actions.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        if let Some(name) = extract_action_name_comment(action) {
            let _ = writeln!(out, "// {name}");
        }
        let _ = writeln!(
            out,
            "action {} {} {{",
            action.identifier,
            format_fourcc_u32(action.tag)
        );
        let _ = writeln!(out, "    deactivates: {}", format_deactivates(action.kind));
        if action.flags != 0 {
            let _ = writeln!(out, "    flags: {}", format_flags(action.flags));
        }
        if action.delay != 0 || action.delay_range != 0 {
            if action.delay_range == 0 {
                let _ = writeln!(out, "    delay: {}", action.delay);
            } else {
                let _ = writeln!(out, "    delay: {}..{}", action.delay, action.delay_range);
            }
        }
        if action.field_1c != 0 {
            let _ = writeln!(out, "    indent: {}", action.field_1c);
        }
        if action.time != 0 {
            let _ = writeln!(out, "    time: {}", action.time);
        }

        for param in &action.parameters {
            let kw = parameter_kind_keyword(param.kind).unwrap_or("unknown");
            let field = format_field_fourcc(param.name);
            let _ = write!(out, "    {kw} {field} = ");
            if param.count < 0 {
                let _ = writeln!(out, "empty({})", param.count);
                continue;
            }
            match param.kind {
                0 => {
                    out.push('[');
                    for (i, &v) in param.values.iter().enumerate() {
                        if i > 0 {
                            out.push_str(", ");
                        }
                        match v {
                            0 => out.push_str("false"),
                            1 => out.push_str("true"),
                            other => {
                                let _ = write!(out, "{other}");
                            }
                        }
                    }
                    out.push_str("]\n");
                }
                1 => {
                    let _ = writeln!(out, "{}", format_byte_string(&param.values));
                }
                7 | 9 | 10 | 11 | 12 | 22 => {
                    out.push('[');
                    for (i, &v) in param.values.iter().enumerate() {
                        if i > 0 {
                            out.push_str(", ");
                        }
                        out.push_str(&format_fourcc_u32(v as u32));
                    }
                    out.push_str("]\n");
                }
                13 => {
                    out.push('[');
                    for (i, chunk) in param.values.chunks(2).enumerate() {
                        if i > 0 {
                            out.push_str(", ");
                        }
                        if chunk.len() == 2 {
                            let _ = write!(out, "({}, {})", chunk[0], chunk[1]);
                        }
                    }
                    out.push_str("]\n");
                }
                14 => {
                    out.push('[');
                    for (i, chunk) in param.values.chunks(4).enumerate() {
                        if i > 0 {
                            out.push_str(", ");
                        }
                        if chunk.len() == 4 {
                            let _ = write!(
                                out,
                                "({}, {}, {}, {})",
                                chunk[0], chunk[1], chunk[2], chunk[3]
                            );
                        }
                    }
                    out.push_str("]\n");
                }
                18 => {
                    out.push('[');
                    for (i, chunk) in param.values.chunks(3).enumerate() {
                        if i > 0 {
                            out.push_str(", ");
                        }
                        if chunk.len() == 3 {
                            let _ = write!(out, "({}, {}, {})", chunk[0], chunk[1], chunk[2]);
                        }
                    }
                    out.push_str("]\n");
                }
                _ => {
                    out.push('[');
                    for (i, &v) in param.values.iter().enumerate() {
                        if i > 0 {
                            out.push_str(", ");
                        }
                        let _ = write!(out, "{v}");
                    }
                    out.push_str("]\n");
                }
            }
        }
        out.push_str("}\n");
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TokenKind {
    Ident(String),
    Number(String),
    Str(Vec<u8>),
    FourCc([u8; 4]),
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    LParen,
    RParen,
    Colon,
    Comma,
    Equals,
    DotDot,
    Eof,
}

#[derive(Debug, Clone)]
struct Token {
    kind: TokenKind,
    line: usize,
    column: usize,
}

struct Lexer<'a> {
    bytes: &'a [u8],
    pos: usize,
    line: usize,
    col: usize,
}

impl<'a> Lexer<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            bytes: src.as_bytes(),
            pos: 0,
            line: 1,
            col: 1,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn peek_next(&self) -> Option<u8> {
        self.bytes.get(self.pos + 1).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let b = self.bytes.get(self.pos).copied()?;
        self.pos += 1;
        if b == b'\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(b)
    }

    fn err(&self, line: usize, col: usize, msg: impl Into<String>) -> ScriptCompileError {
        ScriptCompileError {
            line,
            column: col,
            message: msg.into(),
        }
    }

    fn skip_ws_and_comments(&mut self) -> Result<(), ScriptCompileError> {
        loop {
            while let Some(b) = self.peek() {
                if b.is_ascii_whitespace() {
                    self.bump();
                } else {
                    break;
                }
            }
            match (self.peek(), self.peek_next()) {
                (Some(b'/'), Some(b'/')) | (Some(b'#'), _) => {
                    while let Some(b) = self.bump() {
                        if b == b'\n' {
                            break;
                        }
                    }
                }
                (Some(b'/'), Some(b'*')) => {
                    let start_line = self.line;
                    let start_col = self.col;
                    self.bump();
                    self.bump();
                    let mut closed = false;
                    while let Some(b) = self.bump() {
                        if b == b'*' && self.peek() == Some(b'/') {
                            self.bump();
                            closed = true;
                            break;
                        }
                    }
                    if !closed {
                        return Err(self.err(start_line, start_col, "unterminated block comment"));
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    fn read_escape(&mut self, line: usize, col: usize) -> Result<u8, ScriptCompileError> {
        let Some(esc) = self.bump() else {
            return Err(self.err(line, col, "unexpected end of input in escape sequence"));
        };
        match esc {
            b'"' => Ok(b'"'),
            b'\'' => Ok(b'\''),
            b'\\' => Ok(b'\\'),
            b'n' => Ok(b'\n'),
            b'r' => Ok(b'\r'),
            b't' => Ok(b'\t'),
            b'0' => Ok(0),
            b'x' => {
                let h1 = self
                    .bump()
                    .and_then(|c| (c as char).to_digit(16))
                    .ok_or_else(|| self.err(line, col, "invalid \\x hex escape"))?;
                let h2 = self
                    .bump()
                    .and_then(|c| (c as char).to_digit(16))
                    .ok_or_else(|| self.err(line, col, "invalid \\x hex escape"))?;
                Ok(((h1 << 4) | h2) as u8)
            }
            other => Err(self.err(line, col, format!("unknown escape '\\{}'", other as char))),
        }
    }

    fn tokenize(mut self) -> Result<Vec<Token>, ScriptCompileError> {
        let mut tokens = Vec::new();
        loop {
            self.skip_ws_and_comments()?;
            let line = self.line;
            let col = self.col;
            let Some(b) = self.peek() else {
                tokens.push(Token {
                    kind: TokenKind::Eof,
                    line,
                    column: col,
                });
                return Ok(tokens);
            };
            match b {
                b'{' => {
                    self.bump();
                    tokens.push(Token {
                        kind: TokenKind::LBrace,
                        line,
                        column: col,
                    });
                }
                b'}' => {
                    self.bump();
                    tokens.push(Token {
                        kind: TokenKind::RBrace,
                        line,
                        column: col,
                    });
                }
                b'[' => {
                    self.bump();
                    tokens.push(Token {
                        kind: TokenKind::LBracket,
                        line,
                        column: col,
                    });
                }
                b']' => {
                    self.bump();
                    tokens.push(Token {
                        kind: TokenKind::RBracket,
                        line,
                        column: col,
                    });
                }
                b'(' => {
                    self.bump();
                    tokens.push(Token {
                        kind: TokenKind::LParen,
                        line,
                        column: col,
                    });
                }
                b')' => {
                    self.bump();
                    tokens.push(Token {
                        kind: TokenKind::RParen,
                        line,
                        column: col,
                    });
                }
                b':' => {
                    self.bump();
                    tokens.push(Token {
                        kind: TokenKind::Colon,
                        line,
                        column: col,
                    });
                }
                b',' => {
                    self.bump();
                    tokens.push(Token {
                        kind: TokenKind::Comma,
                        line,
                        column: col,
                    });
                }
                b'=' => {
                    self.bump();
                    tokens.push(Token {
                        kind: TokenKind::Equals,
                        line,
                        column: col,
                    });
                }
                b'.' if self.peek_next() == Some(b'.') => {
                    self.bump();
                    self.bump();
                    tokens.push(Token {
                        kind: TokenKind::DotDot,
                        line,
                        column: col,
                    });
                }
                b'"' => {
                    self.bump();
                    let mut out = Vec::new();
                    let mut closed = false;
                    while let Some(ch) = self.bump() {
                        if ch == b'"' {
                            closed = true;
                            break;
                        }
                        if ch == b'\\' {
                            out.push(self.read_escape(line, col)?);
                        } else {
                            out.push(ch);
                        }
                    }
                    if !closed {
                        return Err(self.err(line, col, "unterminated string literal"));
                    }
                    tokens.push(Token {
                        kind: TokenKind::Str(out),
                        line,
                        column: col,
                    });
                }
                b'\'' => {
                    self.bump();
                    let mut out = Vec::with_capacity(4);
                    let mut closed = false;
                    while let Some(ch) = self.bump() {
                        if ch == b'\'' {
                            closed = true;
                            break;
                        }
                        if ch == b'\\' {
                            out.push(self.read_escape(line, col)?);
                        } else {
                            out.push(ch);
                        }
                    }
                    if !closed {
                        return Err(self.err(line, col, "unterminated FourCC literal"));
                    }
                    if out.len() != 4 {
                        return Err(self.err(
                            line,
                            col,
                            format!("FourCC literal must be exactly 4 bytes, got {}", out.len()),
                        ));
                    }
                    tokens.push(Token {
                        kind: TokenKind::FourCc([out[0], out[1], out[2], out[3]]),
                        line,
                        column: col,
                    });
                }
                b'-' | b'+' | b'0'..=b'9' => {
                    let start = self.pos;
                    self.bump();
                    while let Some(c) = self.peek() {
                        if c == b'.' && self.peek_next() == Some(b'.') {
                            break;
                        }
                        if c.is_ascii_alphanumeric() || c == b'.' || c == b'_' {
                            self.bump();
                        } else {
                            break;
                        }
                    }
                    let text = std::str::from_utf8(&self.bytes[start..self.pos])
                        .unwrap_or("")
                        .to_owned();
                    tokens.push(Token {
                        kind: TokenKind::Number(text),
                        line,
                        column: col,
                    });
                }
                c if c.is_ascii_alphabetic() || c == b'_' => {
                    let start = self.pos;
                    self.bump();
                    while let Some(ch) = self.peek() {
                        if ch.is_ascii_alphanumeric() || ch == b'_' {
                            self.bump();
                        } else {
                            break;
                        }
                    }
                    let text = std::str::from_utf8(&self.bytes[start..self.pos])
                        .unwrap_or("")
                        .to_owned();
                    tokens.push(Token {
                        kind: TokenKind::Ident(text),
                        line,
                        column: col,
                    });
                }
                other => {
                    return Err(self.err(
                        line,
                        col,
                        format!("unexpected character '{}'", other as char),
                    ));
                }
            }
        }
    }
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self { tokens, pos: 0 }
    }

    fn peek(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().expect("EOF token"))
    }

    fn bump(&mut self) -> Token {
        let tok = self.peek().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn err_at(&self, tok: &Token, msg: impl Into<String>) -> ScriptCompileError {
        ScriptCompileError {
            line: tok.line,
            column: tok.column,
            message: msg.into(),
        }
    }

    fn expect(&mut self, expected: TokenKind, desc: &str) -> Result<Token, ScriptCompileError> {
        let tok = self.bump();
        if tok.kind == expected {
            Ok(tok)
        } else {
            Err(self.err_at(&tok, format!("expected {desc}")))
        }
    }

    fn parse_u32_literal(&mut self) -> Result<u32, ScriptCompileError> {
        let tok = self.bump();
        match &tok.kind {
            TokenKind::Number(s) => parse_u32_str(s)
                .ok_or_else(|| self.err_at(&tok, format!("invalid unsigned integer '{s}'"))),
            _ => Err(self.err_at(&tok, "expected integer literal")),
        }
    }

    fn parse_i32_literal(&mut self, param_kind: Option<i16>) -> Result<i32, ScriptCompileError> {
        let tok = self.bump();
        match &tok.kind {
            TokenKind::Number(s) => parse_i32_with_units(s, param_kind)
                .ok_or_else(|| self.err_at(&tok, format!("invalid numeric value '{s}'"))),
            _ => Err(self.err_at(&tok, "expected numeric literal")),
        }
    }

    fn parse_fourcc_u32(&mut self) -> Result<u32, ScriptCompileError> {
        let tok = self.bump();
        match &tok.kind {
            TokenKind::FourCc(b) => Ok(u32::from_be_bytes(*b)),
            TokenKind::Ident(s) if s == "none" => Ok(u32::MAX),
            TokenKind::Number(s) => parse_u32_str(s)
                .ok_or_else(|| self.err_at(&tok, format!("invalid tag/FourCC '{s}'"))),
            _ => Err(self.err_at(&tok, "expected 'fourcc', 'none', or hex value")),
        }
    }

    fn parse_script(&mut self) -> Result<Vec<MapActionRecord>, ScriptCompileError> {
        let mut actions = Vec::new();
        while self.peek().kind != TokenKind::Eof {
            actions.push(self.parse_action()?);
        }
        Ok(actions)
    }

    fn parse_action(&mut self) -> Result<MapActionRecord, ScriptCompileError> {
        let kw = self.bump();
        match &kw.kind {
            TokenKind::Ident(s) if s == "action" => {}
            _ => return Err(self.err_at(&kw, "expected 'action' keyword")),
        }
        let id_tok = self.peek().clone();
        let id_val = self.parse_u32_literal()?;
        let identifier = u16::try_from(id_val)
            .map_err(|_| self.err_at(&id_tok, format!("action id {id_val} exceeds u16")))?;
        let tag = self.parse_fourcc_u32()?;
        self.expect(TokenKind::LBrace, "'{'")?;

        let mut kind = 0i16;
        let mut flags = 0u32;
        let mut delay = 0i32;
        let mut delay_range = 0i32;
        let mut field_1c = 0u16;
        let mut time = 0i32;
        let mut parameters = Vec::new();

        while self.peek().kind != TokenKind::RBrace {
            if self.peek().kind == TokenKind::Eof {
                return Err(self.err_at(self.peek(), "unexpected end of input inside action block"));
            }
            let head = self.bump();
            let TokenKind::Ident(ref name) = head.kind else {
                return Err(
                    self.err_at(&head, "expected action property or parameter type keyword")
                );
            };
            match name.as_str() {
                "deactivates" => {
                    self.expect(TokenKind::Colon, "':' after deactivates")?;
                    let val_tok = self.bump();
                    kind = match &val_tok.kind {
                        TokenKind::Ident(s) => match s.as_str() {
                            "on_trigger" => 0,
                            "on_execution" => 1,
                            "on_success" => 2,
                            "never" => 3,
                            "on_failure" => 4,
                            other => {
                                return Err(self.err_at(
                                    &val_tok,
                                    format!("unknown deactivation mode '{other}'"),
                                ));
                            }
                        },
                        TokenKind::Number(s) => parse_i32_str(s)
                            .and_then(|v| i16::try_from(v).ok())
                            .ok_or_else(|| {
                                self.err_at(&val_tok, format!("invalid deactivation mode '{s}'"))
                            })?,
                        _ => {
                            return Err(self.err_at(&val_tok, "expected deactivation mode"));
                        }
                    };
                }
                "flags" => {
                    self.expect(TokenKind::Colon, "':' after flags")?;
                    flags = self.parse_flags_list()?;
                }
                "delay" => {
                    self.expect(TokenKind::Colon, "':' after delay")?;
                    delay = self.parse_i32_literal(None)?;
                    if self.peek().kind == TokenKind::DotDot {
                        self.bump();
                        delay_range = self.parse_i32_literal(None)?;
                    } else {
                        delay_range = 0;
                    }
                }
                "indent" => {
                    self.expect(TokenKind::Colon, "':' after indent")?;
                    let tok = self.peek().clone();
                    let val = self.parse_u32_literal()?;
                    field_1c = u16::try_from(val)
                        .map_err(|_| self.err_at(&tok, format!("indent {val} exceeds u16")))?;
                }
                "time" => {
                    self.expect(TokenKind::Colon, "':' after time")?;
                    time = self.parse_i32_literal(None)?;
                }
                other => {
                    let Some(pkind) = parse_parameter_kind(other) else {
                        return Err(self.err_at(
                            &head,
                            format!("unknown property or parameter type '{other}'"),
                        ));
                    };
                    parameters.push(self.parse_parameter(pkind)?);
                }
            }
        }
        self.expect(TokenKind::RBrace, "'}'")?;

        Ok(MapActionRecord {
            identifier,
            kind,
            tag,
            flags,
            delay,
            delay_range,
            field_1c,
            time,
            param_offset: 0,
            param_size: 0,
            parameters,
        })
    }

    fn parse_flags_list(&mut self) -> Result<u32, ScriptCompileError> {
        let mut mask = 0u32;
        loop {
            let tok = self.bump();
            match &tok.kind {
                TokenKind::Ident(s) => match s.as_str() {
                    "none" => {}
                    other => {
                        let bit = FLAG_NAMES
                            .iter()
                            .find(|(_, name)| *name == other)
                            .map(|&(bit, _)| bit)
                            .ok_or_else(|| {
                                self.err_at(&tok, format!("unknown action flag '{other}'"))
                            })?;
                        mask |= bit;
                    }
                },
                TokenKind::Number(s) => {
                    let bits = parse_u32_str(s)
                        .ok_or_else(|| self.err_at(&tok, format!("invalid flag mask '{s}'")))?;
                    mask |= bits;
                }
                _ => return Err(self.err_at(&tok, "expected flag name or bitmask")),
            }
            if self.peek().kind == TokenKind::Comma {
                self.bump();
            } else {
                break;
            }
        }
        Ok(mask)
    }

    fn parse_parameter(&mut self, kind: i16) -> Result<MapActionParameter, ScriptCompileError> {
        let field_u32 = self.parse_fourcc_u32()?;
        let name = FourCC::new(field_u32.to_be_bytes());
        self.expect(TokenKind::Equals, "'=' after parameter name")?;

        if let TokenKind::Ident(ref s) = self.peek().kind
            && s == "empty"
        {
            self.bump();
            self.expect(TokenKind::LParen, "'(' after empty")?;
            let count_tok = self.peek().clone();
            let raw_count = self.parse_i32_literal(None)?;
            let count = i16::try_from(raw_count)
                .map_err(|_| self.err_at(&count_tok, format!("count {raw_count} exceeds i16")))?;
            if count > 0 {
                return Err(self.err_at(&count_tok, "empty(n) requires n <= 0"));
            }
            self.expect(TokenKind::RParen, "')'")?;
            return Ok(MapActionParameter {
                kind,
                count,
                name,
                values: Vec::new(),
            });
        }

        let (count, values) = match kind {
            0 => self.parse_list_or_single(|p| p.parse_flag_elem())?,
            1 => {
                if let TokenKind::Str(bytes) = &self.peek().kind {
                    let bytes = bytes.clone();
                    self.bump();
                    let count = i16::try_from(bytes.len()).map_err(|_| {
                        self.err_at(self.peek(), "string parameter length exceeds i16")
                    })?;
                    (count, bytes.into_iter().map(i32::from).collect())
                } else {
                    self.parse_list_or_single(|p| {
                        let v = p.parse_i32_literal(None)?;
                        Ok(vec![v & 0xff])
                    })?
                }
            }
            7 | 9 | 10 | 11 | 12 | 22 => self.parse_list_or_single(|p| {
                let fcc = p.parse_fourcc_u32()?;
                Ok(vec![fcc as i32])
            })?,
            13 => self.parse_list_or_single(|p| p.parse_tuple(2, Some(6)))?,
            14 => self.parse_list_or_single(|p| p.parse_tuple(4, Some(6)))?,
            18 => self.parse_list_or_single(|p| p.parse_tuple(3, Some(6)))?,
            _ => {
                let width = PARAMETER_TYPE_WIDTHS
                    .get(kind as usize)
                    .copied()
                    .unwrap_or(4);
                self.parse_list_or_single(|p| {
                    let tok = p.peek().clone();
                    let v = p.parse_i32_literal(Some(kind))?;
                    if width == 2 && i16::try_from(v).is_err() {
                        return Err(p.err_at(&tok, format!("value {v} out of i16 range")));
                    }
                    Ok(vec![v])
                })?
            }
        };

        Ok(MapActionParameter {
            kind,
            count,
            name,
            values,
        })
    }

    fn parse_flag_elem(&mut self) -> Result<Vec<i32>, ScriptCompileError> {
        let tok = self.bump();
        match &tok.kind {
            TokenKind::Ident(s) if s == "true" => Ok(vec![1]),
            TokenKind::Ident(s) if s == "false" => Ok(vec![0]),
            TokenKind::Number(s) => {
                let v = parse_i32_str(s)
                    .ok_or_else(|| self.err_at(&tok, format!("invalid flag value '{s}'")))?;
                if !(0..=255).contains(&v) {
                    return Err(self.err_at(&tok, format!("flag byte {v} out of range 0..=255")));
                }
                Ok(vec![v])
            }
            _ => Err(self.err_at(&tok, "expected true, false, or byte value")),
        }
    }

    fn parse_tuple(
        &mut self,
        arity: usize,
        unit_kind: Option<i16>,
    ) -> Result<Vec<i32>, ScriptCompileError> {
        self.expect(TokenKind::LParen, "'('")?;
        let mut vals = Vec::with_capacity(arity);
        for i in 0..arity {
            if i > 0 {
                self.expect(TokenKind::Comma, "',' inside tuple")?;
            }
            vals.push(self.parse_i32_literal(unit_kind)?);
        }
        self.expect(TokenKind::RParen, "')'")?;
        Ok(vals)
    }

    fn parse_list_or_single<F>(
        &mut self,
        mut parse_elem: F,
    ) -> Result<(i16, Vec<i32>), ScriptCompileError>
    where
        F: FnMut(&mut Self) -> Result<Vec<i32>, ScriptCompileError>,
    {
        let mut values = Vec::new();
        let mut elem_count = 0usize;
        if self.peek().kind == TokenKind::LBracket {
            self.bump();
            while self.peek().kind != TokenKind::RBracket {
                if self.peek().kind == TokenKind::Eof {
                    return Err(self.err_at(self.peek(), "unterminated '[' list"));
                }
                values.extend(parse_elem(self)?);
                elem_count += 1;
                if self.peek().kind == TokenKind::Comma {
                    self.bump();
                } else {
                    break;
                }
            }
            self.expect(TokenKind::RBracket, "']'")?;
        } else {
            values.extend(parse_elem(self)?);
            elem_count = 1;
        }
        let count = i16::try_from(elem_count)
            .map_err(|_| self.err_at(self.peek(), "parameter element count exceeds i16"))?;
        Ok((count, values))
    }
}

fn parse_u32_str(s: &str) -> Option<u32> {
    let clean = s.replace('_', "");
    if let Some(hex) = clean
        .strip_prefix("0x")
        .or_else(|| clean.strip_prefix("0X"))
    {
        u32::from_str_radix(hex, 16).ok()
    } else {
        clean.parse::<u32>().ok()
    }
}

fn parse_i32_str(s: &str) -> Option<i32> {
    let clean = s.replace('_', "");
    if let Some(hex) = clean
        .strip_prefix("0x")
        .or_else(|| clean.strip_prefix("0X"))
    {
        u32::from_str_radix(hex, 16).ok().map(|v| v as i32)
    } else if let Some(hex) = clean
        .strip_prefix("-0x")
        .or_else(|| clean.strip_prefix("-0X"))
    {
        i64::from_str_radix(hex, 16)
            .ok()
            .and_then(|v| i32::try_from(-v).ok())
    } else {
        clean.parse::<i32>().ok()
    }
}

fn parse_i32_with_units(s: &str, param_kind: Option<i16>) -> Option<i32> {
    if let Some(v) = parse_i32_str(s) {
        return Some(v);
    }
    if let Some(deg_str) = s.strip_suffix("deg")
        && let Ok(deg) = deg_str.parse::<f64>()
    {
        let raw = (deg.rem_euclid(360.0) / 360.0 * 65536.0).round() as i64;
        return Some((raw as u16) as i16 as i32);
    }
    if let Some(w_str) = s.strip_suffix('w')
        && let Ok(w) = w_str.parse::<f64>()
    {
        return Some((w * 512.0).round() as i32);
    }
    if let Some(f_str) = s.strip_suffix('f')
        && let Ok(f) = f_str.parse::<f64>()
    {
        return Some((f * 65536.0).round() as i32);
    }
    if let Ok(f) = s.parse::<f64>() {
        return match param_kind {
            Some(4) => {
                let raw = (f.rem_euclid(360.0) / 360.0 * 65536.0).round() as i64;
                Some((raw as u16) as i16 as i32)
            }
            Some(6) => Some((f * 512.0).round() as i32),
            Some(8) => Some((f * 65536.0).round() as i32),
            _ => None,
        };
    }
    None
}

pub fn compile_map_actions(source: &str) -> Result<MeshMapActions, ScriptCompileError> {
    let tokens = Lexer::new(source).tokenize()?;
    let mut parser = Parser::new(tokens);
    let actions = parser.parse_script()?;
    if actions.is_empty() {
        return Ok(MeshMapActions::default());
    }
    let temp = MeshMapActions {
        actions,
        param_buffer_le: Vec::new(),
    };
    let bytes = temp.to_bytes().map_err(|e| ScriptCompileError {
        line: 1,
        column: 1,
        message: e.to_string(),
    })?;
    let mut header = vec![0u8; 1024 + bytes.len()];
    header[MeshMapActions::HEADER_OFFSET..MeshMapActions::HEADER_OFFSET + 4]
        .copy_from_slice(&(temp.actions.len() as u32).to_be_bytes());
    header[MeshMapActions::HEADER_OFFSET + 4..MeshMapActions::HEADER_OFFSET + 8]
        .copy_from_slice(&0u32.to_be_bytes());
    header[MeshMapActions::HEADER_OFFSET + 8..MeshMapActions::HEADER_OFFSET + 12]
        .copy_from_slice(&(bytes.len() as u32).to_be_bytes());
    header[1024..].copy_from_slice(&bytes);
    MeshMapActions::from_mesh_bytes(&header).map_err(|msg| ScriptCompileError {
        line: 1,
        column: 1,
        message: msg,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_all_23_parameter_types_and_comments() {
        let src = r#"
// Sample Myth III map action testing every parameter type 0..=22
# Hash comment
/* Block comment */
action 100 'ctrl' {
    deactivates: never
    flags: initially_active, no_initial_delay
    delay: 90..30
    indent: 2
    time: 120
    flag 'p000' = [true, false]
    string 'name' = "Test Action\0"
    monster 'p002' = [10001, -2]
    action 'p003' = [100, 101]
    angle 'p004' = [90deg, 16384]
    int 'p005' = [-42, 1024]
    distance 'p006' = [2.5w, 512]
    field 'p007' = ['subj']
    fixed 'p008' = [1.5f, 65536]
    prgr 'p009' = ['pr01', none]
    stli 'p010' = ['st01']
    soun 'p011' = ['sn01']
    proj 'p012' = ['pj01']
    point2d 'p013' = [(1000, 2000), (3000, 4000)]
    rect2d 'p014' = [(10, 20, 30, 40)]
    object 'p015' = [7]
    model 'p016' = [8]
    sound_source 'p017' = [9]
    point3d 'p018' = [(100, 200, 300)]
    lpgr 'p019' = [11]
    model_anim 'p020' = [12]
    scenery 'p021' = [13, 14]
    scen_tag 'p022' = ['tree']
}
"#;
        let compiled = compile_map_actions(src).expect("compile all 23 parameter types");
        assert_eq!(compiled.actions.len(), 1);
        let a = &compiled.actions[0];
        assert_eq!(a.identifier, 100);
        assert_eq!(a.kind, 3);
        assert_eq!(a.tag, u32::from_be_bytes(*b"ctrl"));
        assert_eq!(
            a.flags,
            MAP_ACTION_FLAG_INITIALLY_ACTIVE | MAP_ACTION_FLAG_NO_INITIAL_DELAY
        );
        assert_eq!(
            (a.delay, a.delay_range, a.field_1c, a.time),
            (90, 30, 2, 120)
        );
        assert_eq!(a.parameters.len(), 23);
        for (i, p) in a.parameters.iter().enumerate() {
            assert_eq!(p.kind, i as i16);
        }
        assert_eq!(a.parameters[4].values, vec![16384, 16384]);
        assert_eq!(a.parameters[6].values, vec![1280, 512]);
        assert_eq!(a.parameters[8].values, vec![98304, 65536]);

        let text = decompile_map_actions(&compiled);
        let recompiled = compile_map_actions(&text).expect("recompile decompiled script");
        assert_eq!(compiled, recompiled);
    }

    #[test]
    fn reports_line_number_on_syntax_error() {
        let bad = "action 1 'ctrl' {\n    deactivates: bogus_mode\n}\n";
        let err = compile_map_actions(bad).unwrap_err();
        assert_eq!(err.line, 2);
        assert!(err.message.contains("bogus_mode"));
    }
}
