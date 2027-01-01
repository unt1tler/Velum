use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use super::{FileKind, FileTag, classify_ext_lower, format_relative_time_with_day, format_size};

const REGEX_MAX_PATTERN_LEN: usize = 1024;
const REGEX_MAX_DEPTH: usize = 64;
const REGEX_MAX_STATES: usize = 4096;
const REGEX_MAX_REPEAT: usize = 128;
const REGEX_MAX_STEPS: usize = 200_000;

#[derive(Clone, Debug)]
enum CharClassItem {
    Literal(char),
    Range(char, char),
    Digit,
    NonDigit,
    Word,
    NonWord,
    Space,
    NonSpace,
}

#[derive(Clone, Debug)]
struct CharClass {
    negated: bool,
    items: Vec<CharClassItem>,
}

impl CharClass {
    fn matches(&self, ch: char) -> bool {
        let mut hit = false;
        for item in &self.items {
            let ok = match *item {
                CharClassItem::Literal(c) => chars_eq_ci(ch, c),
                CharClassItem::Range(lo, hi) => char_in_range_ci(ch, lo, hi),
                CharClassItem::Digit => ch.is_ascii_digit(),
                CharClassItem::NonDigit => !ch.is_ascii_digit(),
                CharClassItem::Word => ch.is_ascii_alphanumeric() || ch == '_',
                CharClassItem::NonWord => !(ch.is_ascii_alphanumeric() || ch == '_'),
                CharClassItem::Space => ch.is_whitespace(),
                CharClassItem::NonSpace => !ch.is_whitespace(),
            };
            if ok {
                hit = true;
                break;
            }
        }
        if self.negated { !hit } else { hit }
    }
}

#[derive(Clone, Debug)]
enum Matcher {
    Any,
    Literal(char),
    Class(CharClass),
    Digit,
    NonDigit,
    Word,
    NonWord,
    Space,
    NonSpace,
}

impl Matcher {
    #[inline]
    fn matches(&self, ch: char) -> bool {
        match self {
            Self::Any => ch != '\n',
            Self::Literal(c) => chars_eq_ci(ch, *c),
            Self::Class(cls) => cls.matches(ch),
            Self::Digit => ch.is_ascii_digit(),
            Self::NonDigit => !ch.is_ascii_digit(),
            Self::Word => ch.is_ascii_alphanumeric() || ch == '_',
            Self::NonWord => !(ch.is_ascii_alphanumeric() || ch == '_'),
            Self::Space => ch.is_whitespace(),
            Self::NonSpace => !ch.is_whitespace(),
        }
    }
}

#[inline]
fn chars_eq_ci(a: char, b: char) -> bool {
    if a.is_ascii() && b.is_ascii() {
        a.to_ascii_lowercase() == b.to_ascii_lowercase()
    } else {
        a == b || a.to_lowercase().eq(b.to_lowercase())
    }
}

#[inline]
fn char_in_range_ci(ch: char, lo: char, hi: char) -> bool {
    if ch >= lo && ch <= hi {
        return true;
    }
    if ch.is_ascii() && lo.is_ascii() && hi.is_ascii() {
        let cl = ch.to_ascii_lowercase();
        let cu = ch.to_ascii_uppercase();
        (cl >= lo && cl <= hi) || (cu >= lo && cu <= hi)
    } else {
        false
    }
}

#[derive(Clone, Debug)]
enum RegexAst {
    Empty,
    AnchorStart,
    AnchorEnd,
    Match(Matcher),
    Concat(Vec<RegexAst>),
    Alt(Vec<RegexAst>),
    Repeat {
        node: Box<RegexAst>,
        min: usize,
        max: Option<usize>,
    },
}

impl RegexAst {
    fn starts_with_anchor(&self) -> bool {
        match self {
            Self::AnchorStart => true,
            Self::Concat(items) => items.first().map(|n| n.starts_with_anchor()).unwrap_or(false),
            Self::Alt(branches) => !branches.is_empty() && branches.iter().all(|b| b.starts_with_anchor()),
            Self::Repeat { node, min, .. } => *min > 0 && node.starts_with_anchor(),
            _ => false,
        }
    }
}

struct RegexParser {
    chars: Vec<char>,
    pos: usize,
}

impl RegexParser {
    fn new(pattern: &str) -> Self {
        Self {
            chars: pattern.chars().collect(),
            pos: 0,
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<char> {
        let ch = self.chars.get(self.pos).copied()?;
        self.pos += 1;
        Some(ch)
    }

    fn parse(&mut self) -> Result<RegexAst, String> {
        let ast = self.parse_alt(0)?;
        if self.pos < self.chars.len() {
            return Err("unexpected closing parenthesis".to_string());
        }
        Ok(ast)
    }

    fn parse_alt(&mut self, depth: usize) -> Result<RegexAst, String> {
        if depth > REGEX_MAX_DEPTH {
            return Err("regex nesting depth exceeded".to_string());
        }
        let mut branches = Vec::new();
        loop {
            branches.push(self.parse_concat(depth)?);
            if self.peek() == Some('|') {
                self.pos += 1;
            } else {
                break;
            }
        }
        if branches.len() == 1 {
            Ok(branches.pop().unwrap())
        } else {
            Ok(RegexAst::Alt(branches))
        }
    }

    fn parse_concat(&mut self, depth: usize) -> Result<RegexAst, String> {
        let mut items = Vec::new();
        while let Some(ch) = self.peek() {
            if ch == ')' || ch == '|' {
                break;
            }
            let mut atom = self.parse_atom(depth)?;
            if let Some(q) = self.peek() {
                if matches!(q, '*' | '+' | '?' | '{') {
                    if matches!(atom, RegexAst::AnchorStart | RegexAst::AnchorEnd) {
                        return Err("cannot quantify anchor".to_string());
                    }
                    let (min, max) = self.parse_quantifier()?;
                    if self.peek() == Some('?') {
                        self.pos += 1;
                    }
                    if matches!(self.peek(), Some('*' | '+' | '?' | '{')) {
                        return Err("unexpected nested quantifier".to_string());
                    }
                    if !(min == 1 && max == Some(1)) {
                        atom = RegexAst::Repeat {
                            node: Box::new(atom),
                            min,
                            max,
                        };
                    }
                }
            }
            items.push(atom);
        }
        if items.is_empty() {
            Ok(RegexAst::Empty)
        } else if items.len() == 1 {
            Ok(items.pop().unwrap())
        } else {
            Ok(RegexAst::Concat(items))
        }
    }

    fn parse_quantifier(&mut self) -> Result<(usize, Option<usize>), String> {
        match self.next() {
            Some('*') => Ok((0, None)),
            Some('+') => Ok((1, None)),
            Some('?') => Ok((0, Some(1))),
            Some('{') => {
                let min = self.parse_uint()?;
                if min > REGEX_MAX_REPEAT {
                    return Err("repeat count exceeds limit".to_string());
                }
                match self.next() {
                    Some('}') => Ok((min, Some(min))),
                    Some(',') => {
                        if self.peek() == Some('}') {
                            self.pos += 1;
                            Ok((min, None))
                        } else {
                            let max = self.parse_uint()?;
                            if max > REGEX_MAX_REPEAT {
                                return Err("repeat count exceeds limit".to_string());
                            }
                            if max < min {
                                return Err("invalid repeat range".to_string());
                            }
                            if self.next() != Some('}') {
                                return Err("unclosed repeat quantifier".to_string());
                            }
                            Ok((min, Some(max)))
                        }
                    }
                    _ => Err("invalid repeat quantifier".to_string()),
                }
            }
            _ => Err("invalid quantifier".to_string()),
        }
    }

    fn parse_uint(&mut self) -> Result<usize, String> {
        let start = self.pos;
        let mut val: usize = 0;
        while let Some(ch) = self.peek() {
            if let Some(d) = ch.to_digit(10) {
                self.pos += 1;
                val = val
                    .checked_mul(10)
                    .and_then(|v| v.checked_add(d as usize))
                    .ok_or_else(|| "repeat count overflow".to_string())?;
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err("expected number in quantifier".to_string());
        }
        Ok(val)
    }

    fn parse_atom(&mut self, depth: usize) -> Result<RegexAst, String> {
        match self.next() {
            Some('^') => Ok(RegexAst::AnchorStart),
            Some('$') => Ok(RegexAst::AnchorEnd),
            Some('.') => Ok(RegexAst::Match(Matcher::Any)),
            Some('(') => {
                if self.chars.get(self.pos..self.pos + 2) == Some(&['?', ':']) {
                    self.pos += 2;
                }
                let inner = self.parse_alt(depth + 1)?;
                if self.next() != Some(')') {
                    return Err("unclosed group".to_string());
                }
                Ok(inner)
            }
            Some('*' | '+' | '?' | '{') => Err("quantifier has no preceding atom".to_string()),
            Some('[') => self.parse_class().map(|c| RegexAst::Match(Matcher::Class(c))),
            Some('\\') => self.parse_escape_matcher().map(RegexAst::Match),
            Some(c) => Ok(RegexAst::Match(Matcher::Literal(c))),
            None => Err("unexpected end of pattern".to_string()),
        }
    }

    fn parse_escape_matcher(&mut self) -> Result<Matcher, String> {
        let Some(esc) = self.next() else {
            return Err("trailing backslash".to_string());
        };
        Ok(match esc {
            'd' => Matcher::Digit,
            'D' => Matcher::NonDigit,
            'w' => Matcher::Word,
            'W' => Matcher::NonWord,
            's' => Matcher::Space,
            'S' => Matcher::NonSpace,
            'n' => Matcher::Literal('\n'),
            'r' => Matcher::Literal('\r'),
            't' => Matcher::Literal('\t'),
            other => Matcher::Literal(other),
        })
    }

    fn parse_class(&mut self) -> Result<CharClass, String> {
        let mut negated = false;
        if self.peek() == Some('^') {
            negated = true;
            self.pos += 1;
        }
        let mut items = Vec::new();
        let mut first = true;
        loop {
            let Some(ch) = self.next() else {
                return Err("unclosed character class".to_string());
            };
            if ch == ']' && !first {
                break;
            }
            let was_first = first;
            first = false;
            if was_first && ch == '-' {
                items.push(CharClassItem::Literal('-'));
                continue;
            }
            let start_ch = if ch == '\\' {
                let Some(esc) = self.next() else {
                    return Err("trailing backslash in character class".to_string());
                };
                match esc {
                    'd' => {
                        items.push(CharClassItem::Digit);
                        continue;
                    }
                    'D' => {
                        items.push(CharClassItem::NonDigit);
                        continue;
                    }
                    'w' => {
                        items.push(CharClassItem::Word);
                        continue;
                    }
                    'W' => {
                        items.push(CharClassItem::NonWord);
                        continue;
                    }
                    's' => {
                        items.push(CharClassItem::Space);
                        continue;
                    }
                    'S' => {
                        items.push(CharClassItem::NonSpace);
                        continue;
                    }
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    other => other,
                }
            } else {
                ch
            };

            if self.peek() == Some('-') && self.chars.get(self.pos + 1).copied() != Some(']') {
                self.pos += 1;
                let Some(ec) = self.next() else {
                    return Err("unclosed character class".to_string());
                };
                let end_ch = if ec == '\\' {
                    let Some(esc2) = self.next() else {
                        return Err("trailing backslash in character class".to_string());
                    };
                    match esc2 {
                        'd' | 'D' | 'w' | 'W' | 's' | 'S' => {
                            return Err("invalid range in character class".to_string());
                        }
                        'n' => '\n',
                        'r' => '\r',
                        't' => '\t',
                        other => other,
                    }
                } else {
                    ec
                };
                if start_ch > end_ch {
                    return Err("character class range out of order".to_string());
                }
                items.push(CharClassItem::Range(start_ch, end_ch));
            } else {
                items.push(CharClassItem::Literal(start_ch));
            }
        }
        if items.is_empty() {
            return Err("empty character class".to_string());
        }
        Ok(CharClass { negated, items })
    }
}

#[derive(Clone, Debug)]
enum Inst {
    Match,
    Char(Matcher, usize),
    Split(usize, usize),
    Jump(usize),
    AssertStart(usize),
    AssertEnd(usize),
}

struct RegexCompiler {
    insts: Vec<Inst>,
}

impl RegexCompiler {
    fn new() -> Self {
        Self {
            insts: Vec::with_capacity(32),
        }
    }

    fn emit(&mut self, inst: Inst) -> Result<usize, String> {
        if self.insts.len() >= REGEX_MAX_STATES {
            return Err("regex complexity limit exceeded".to_string());
        }
        let idx = self.insts.len();
        self.insts.push(inst);
        Ok(idx)
    }

    fn compile_node(&mut self, ast: &RegexAst, next: usize) -> Result<usize, String> {
        match ast {
            RegexAst::Empty => Ok(next),
            RegexAst::AnchorStart => self.emit(Inst::AssertStart(next)),
            RegexAst::AnchorEnd => self.emit(Inst::AssertEnd(next)),
            RegexAst::Match(m) => self.emit(Inst::Char(m.clone(), next)),
            RegexAst::Concat(items) => {
                let mut cur = next;
                for item in items.iter().rev() {
                    cur = self.compile_node(item, cur)?;
                }
                Ok(cur)
            }
            RegexAst::Alt(branches) => {
                if branches.is_empty() {
                    return Ok(next);
                }
                let mut cur = self.compile_node(branches.last().unwrap(), next)?;
                for b in branches[..branches.len() - 1].iter().rev() {
                    let b_entry = self.compile_node(b, next)?;
                    cur = self.emit(Inst::Split(b_entry, cur))?;
                }
                Ok(cur)
            }
            RegexAst::Repeat { node, min, max } => {
                let mut cur = next;
                match max {
                    None => {
                        let split = self.emit(Inst::Jump(0))?;
                        let body = self.compile_node(node, split)?;
                        self.insts[split] = Inst::Split(body, next);
                        cur = split;
                    }
                    Some(max_n) => {
                        let opt = max_n.saturating_sub(*min);
                        for _ in 0..opt {
                            let opt_entry = self.compile_node(node, cur)?;
                            cur = self.emit(Inst::Split(opt_entry, cur))?;
                        }
                    }
                }
                for _ in 0..*min {
                    cur = self.compile_node(node, cur)?;
                }
                Ok(cur)
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct SimpleRegex {
    pattern: String,
    insts: Vec<Inst>,
    start: usize,
    anchored_start: bool,
}

impl SimpleRegex {
    pub fn compile(pattern: &str) -> Result<Self, String> {
        if pattern.len() > REGEX_MAX_PATTERN_LEN {
            return Err("regex pattern too long".to_string());
        }
        let mut parser = RegexParser::new(pattern);
        let ast = parser.parse()?;
        let anchored_start = ast.starts_with_anchor();
        let mut compiler = RegexCompiler::new();
        let match_pc = compiler.emit(Inst::Match)?;
        let start = compiler.compile_node(&ast, match_pc)?;
        Ok(Self {
            pattern: pattern.to_string(),
            insts: compiler.insts,
            start,
            anchored_start,
        })
    }

    pub fn pattern(&self) -> &str {
        &self.pattern
    }

    pub fn is_match(&self, haystack: &str) -> bool {
        let n_states = self.insts.len();
        if n_states == 0 {
            return false;
        }
        if haystack.is_ascii() {
            let bytes = haystack.as_bytes();
            self.run_nfa(bytes.len(), |i| bytes[i] as char)
        } else {
            let chars: Vec<char> = haystack.chars().collect();
            self.run_nfa(chars.len(), |i| chars[i])
        }
    }

    fn run_nfa(&self, len: usize, char_at: impl Fn(usize) -> char) -> bool {
        let n_states = self.insts.len();
        let mut visited = vec![0u32; n_states];
        let mut gen_stamp = 1u32;
        let mut active: Vec<usize> = Vec::with_capacity(n_states.min(64));
        let mut next_active: Vec<usize> = Vec::with_capacity(n_states.min(64));
        let mut eps_stack: Vec<usize> = Vec::with_capacity(n_states.min(64));
        let mut char_states: Vec<usize> = Vec::with_capacity(n_states.min(64));
        let mut steps = 0usize;

        active.push(self.start);

        for pos in 0..=len {
            let at_start = pos == 0;
            let at_end = pos == len;
            gen_stamp = gen_stamp.wrapping_add(1).max(1);
            eps_stack.clear();
            for &pc in &active {
                eps_stack.push(pc);
            }
            if pos > 0 && !self.anchored_start {
                eps_stack.push(self.start);
            }
            char_states.clear();

            while let Some(pc) = eps_stack.pop() {
                steps += 1;
                if steps > REGEX_MAX_STEPS {
                    return false;
                }
                if visited[pc] == gen_stamp {
                    continue;
                }
                visited[pc] = gen_stamp;
                match self.insts[pc] {
                    Inst::Match => return true,
                    Inst::Jump(t) => eps_stack.push(t),
                    Inst::Split(a, b) => {
                        eps_stack.push(b);
                        eps_stack.push(a);
                    }
                    Inst::AssertStart(t) => {
                        if at_start {
                            eps_stack.push(t);
                        }
                    }
                    Inst::AssertEnd(t) => {
                        if at_end {
                            eps_stack.push(t);
                        }
                    }
                    Inst::Char(_, _) => char_states.push(pc),
                }
            }

            if pos == len {
                break;
            }

            let ch = char_at(pos);
            next_active.clear();
            for &pc in &char_states {
                steps += 1;
                if steps > REGEX_MAX_STEPS {
                    return false;
                }
                if let Inst::Char(ref matcher, target) = self.insts[pc] {
                    if matcher.matches(ch) {
                        next_active.push(target);
                    }
                }
            }

            if next_active.is_empty() && self.anchored_start {
                return false;
            }
            std::mem::swap(&mut active, &mut next_active);
        }

        false
    }

    pub fn match_end_at(&self, haystack: &str, start_pos: usize) -> Option<usize> {
        let n_states = self.insts.len();
        if n_states == 0 {
            return None;
        }
        let mut active: Vec<usize> = vec![self.start];
        let mut next_active: Vec<usize> = Vec::with_capacity(n_states);
        let mut eps_stack: Vec<usize> = Vec::with_capacity(n_states);
        let mut char_states: Vec<usize> = Vec::with_capacity(n_states);
        let mut visited: Vec<u32> = vec![0; n_states];
        let mut gen_stamp: u32 = 0;
        let mut steps: usize = 0;
        let chars: Vec<(usize, char)> = haystack.char_indices().collect();
        let len = chars.len();
        let mut best_end: Option<usize> = None;

        for pos in start_pos..=len {
            if active.is_empty() {
                break;
            }
            gen_stamp = gen_stamp.wrapping_add(1).max(1);
            let at_start = pos == 0;
            let at_end = pos == len;
            eps_stack.clear();
            for &pc in &active {
                eps_stack.push(pc);
            }
            char_states.clear();
            while let Some(pc) = eps_stack.pop() {
                steps += 1;
                if steps > REGEX_MAX_STEPS {
                    return best_end;
                }
                if visited[pc] == gen_stamp {
                    continue;
                }
                visited[pc] = gen_stamp;
                match self.insts[pc] {
                    Inst::Match => {
                        let byte_end = if pos < len { chars[pos].0 } else { haystack.len() };
                        best_end = Some(byte_end);
                    }
                    Inst::Jump(t) => eps_stack.push(t),
                    Inst::Split(a, b) => {
                        eps_stack.push(b);
                        eps_stack.push(a);
                    }
                    Inst::AssertStart(t) => {
                        if at_start {
                            eps_stack.push(t);
                        }
                    }
                    Inst::AssertEnd(t) => {
                        if at_end {
                            eps_stack.push(t);
                        }
                    }
                    Inst::Char(_, _) => char_states.push(pc),
                }
            }
            if pos == len || char_states.is_empty() {
                break;
            }
            let ch = chars[pos].1;
            next_active.clear();
            for &pc in &char_states {
                steps += 1;
                if steps > REGEX_MAX_STEPS {
                    return best_end;
                }
                if let Inst::Char(ref matcher, target) = self.insts[pc] {
                    if matcher.matches(ch) {
                        next_active.push(target);
                    }
                }
            }
            std::mem::swap(&mut active, &mut next_active);
        }
        best_end
    }

    pub fn replace_all(&self, haystack: &str, repl: &str) -> String {
        let chars: Vec<(usize, char)> = haystack.char_indices().collect();
        let len = chars.len();
        let mut out = String::with_capacity(haystack.len());
        let mut pos = 0usize;
        let max_pos = if self.anchored_start { 1.min(len + 1) } else { len + 1 };
        while pos < max_pos {
            let start_b = if pos < len { chars[pos].0 } else { haystack.len() };
            if let Some(end_b) = self.match_end_at(haystack, pos) {
                out.push_str(repl);
                if end_b > start_b {
                    while pos < len && chars[pos].0 < end_b {
                        pos += 1;
                    }
                    continue;
                }
            }
            if pos < len {
                out.push(chars[pos].1);
            }
            pos += 1;
        }
        if pos < len {
            out.push_str(&haystack[chars[pos].0..]);
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SizeOp {
    Gt,
    Lt,
    Ge,
    Le,
}

#[derive(Clone, Debug, Default)]
pub struct SearchQuery {
    pub text: String,
    pub exts: Vec<String>,
    pub kinds: Vec<FileKind>,
    pub size_filter: Option<(SizeOp, u64)>,
    pub modified_within_secs: Option<u64>,
    pub scope_dir: Option<PathBuf>,
    pub tag_filter: Option<FileTag>,
    pub contains: Option<String>,
    pub regex_pat: Option<SimpleRegex>,
}

impl SearchQuery {
    pub fn has_filters(&self) -> bool {
        !self.exts.is_empty()
            || !self.kinds.is_empty()
            || self.size_filter.is_some()
            || self.modified_within_secs.is_some()
            || self.scope_dir.is_some()
            || self.tag_filter.is_some()
            || self.contains.is_some()
            || self.regex_pat.is_some()
    }

    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && !self.has_filters()
    }
}

pub fn parse_query(raw: &str) -> SearchQuery {
    parse_query_with_opts(raw, false)
}

pub fn parse_query_with_opts(raw: &str, force_regex: bool) -> SearchQuery {
    let mut q = SearchQuery::default();
    let mut text_parts = Vec::new();

    for token in split_tokens(raw) {
        let low = token.to_ascii_lowercase();
        if let Some(rest) = low
            .strip_prefix("ext:")
            .map(|_| &token[4..])
            .or_else(|| low.strip_prefix("type:").map(|_| &token[5..]))
        {
            for item in rest.trim_matches('"').split(',').filter(|s| !s.is_empty()) {
                let clean = item.trim().trim_start_matches('.').to_ascii_lowercase();
                if matches!(clean.as_str(), "folder" | "folders" | "dir" | "directory") {
                    if !q.kinds.contains(&FileKind::Folder) {
                        q.kinds.push(FileKind::Folder);
                    }
                } else if low.starts_with("type:") {
                    if let Some(kind) = FileKind::from_query_token(&clean) {
                        if !q.kinds.contains(&kind) {
                            q.kinds.push(kind);
                        }
                    } else {
                        q.exts.push(clean);
                    }
                } else {
                    q.exts.push(clean);
                }
            }
        } else if low.starts_with("kind:") {
            let rest = &token[5..];
            for k in rest.trim_matches('"').split(',').filter(|s| !s.is_empty()) {
                if let Some(kind) = FileKind::from_query_token(k) {
                    if !q.kinds.contains(&kind) {
                        q.kinds.push(kind);
                    }
                }
            }
        } else if low.starts_with("size:") {
            if let Some(parsed) = parse_size_expr(token[5..].trim_matches('"')) {
                q.size_filter = Some(parsed);
            }
        } else if let Some(rest) = low
            .strip_prefix("modified:")
            .map(|_| &token[9..])
            .or_else(|| low.strip_prefix("datemodified:").map(|_| &token[13..]))
        {
            if let Some(secs) = parse_duration_secs(rest.trim_matches('"')) {
                q.modified_within_secs = Some(secs);
            }
        } else if low.starts_with("in:") {
            let trimmed = token[3..].trim_matches('"');
            if !trimmed.is_empty() {
                let expanded = if let Some(sub) = trimmed.strip_prefix("~/").or_else(|| trimmed.strip_prefix("~\\")) {
                    dirs_home().join(sub)
                } else if trimmed == "~" {
                    dirs_home()
                } else {
                    PathBuf::from(trimmed)
                };
                q.scope_dir = Some(expanded);
            }
        } else if low.starts_with("tag:") {
            if let Some(t) = FileTag::from_name(token[4..].trim_matches('"')) {
                q.tag_filter = Some(t);
            }
        } else if low.starts_with("contains:") {
            let needle = token[9..].trim_matches('"').to_string();
            if !needle.is_empty() {
                q.contains = Some(needle);
            }
        } else if low.starts_with("regex:") {
            let pat = token[6..].trim_matches('"');
            if !pat.is_empty() {
                if let Ok(re) = SimpleRegex::compile(pat) {
                    q.regex_pat = Some(re);
                }
            }
        } else if low.starts_with("filename:") {
            let cleaned = token[9..].trim_matches('"');
            if !cleaned.is_empty() {
                text_parts.push(cleaned.to_string());
            }
        } else {
            let cleaned = token.trim_matches('"');
            if !cleaned.is_empty() {
                text_parts.push(cleaned.to_string());
            }
        }
    }

    let joined = text_parts.join(" ");
    if force_regex && q.regex_pat.is_none() && !joined.trim().is_empty() {
        if let Ok(re) = SimpleRegex::compile(joined.trim()) {
            q.regex_pat = Some(re);
        } else {
            q.text = joined;
        }
    } else {
        q.text = joined;
    }
    q
}

fn dirs_home() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("SystemDrive")
                .map(|d| PathBuf::from(format!("{}\\", d.to_string_lossy().trim_end_matches(['\\', '/']))))
        })
        .unwrap_or_else(|| PathBuf::from("C:\\"))
}

fn split_tokens(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    for ch in raw.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                cur.push(ch);
            }
            c if c.is_whitespace() && !in_quotes => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn parse_size_expr(expr: &str) -> Option<(SizeOp, u64)> {
    let (op, num_str) = if let Some(s) = expr.strip_prefix(">=") {
        (SizeOp::Ge, s)
    } else if let Some(s) = expr.strip_prefix("<=") {
        (SizeOp::Le, s)
    } else if let Some(s) = expr.strip_prefix('>') {
        (SizeOp::Gt, s)
    } else if let Some(s) = expr.strip_prefix('<') {
        (SizeOp::Lt, s)
    } else {
        (SizeOp::Ge, expr)
    };

    let lower = num_str.trim().to_ascii_lowercase();
    let (digits, mult) = if let Some(d) = lower.strip_suffix("gb") {
        (d, 1024 * 1024 * 1024u64)
    } else if let Some(d) = lower.strip_suffix("mb") {
        (d, 1024 * 1024u64)
    } else if let Some(d) = lower.strip_suffix("kb") {
        (d, 1024u64)
    } else if let Some(d) = lower.strip_suffix('b') {
        (d, 1u64)
    } else {
        (lower.as_str(), 1u64)
    };

    let val: f64 = digits.trim().parse().ok()?;
    Some((op, (val * mult as f64) as u64))
}

fn parse_duration_secs(expr: &str) -> Option<u64> {
    let lower = expr.trim().to_ascii_lowercase();
    match lower.as_str() {
        "today" => return Some(86_400),
        "yesterday" => return Some(2 * 86_400),
        "thisweek" | "week" | "lastweek" => return Some(7 * 86_400),
        "thismonth" | "month" | "lastmonth" => return Some(31 * 86_400),
        "thisyear" | "year" => return Some(365 * 86_400),
        _ => {}
    }
    let (digits, mult) = if let Some(d) = lower.strip_suffix('d') {
        (d, 86_400u64)
    } else if let Some(d) = lower.strip_suffix('h') {
        (d, 3_600u64)
    } else if let Some(d) = lower.strip_suffix('w') {
        (d, 7 * 86_400u64)
    } else if let Some(d) = lower.strip_suffix('m') {
        (d, 30 * 86_400u64)
    } else {
        (lower.as_str(), 86_400u64)
    };
    let n: u64 = digits.trim().parse().ok()?;
    Some(n.saturating_mul(mult))
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn matches_filters(
    _name: &str,
    ext: &str,
    is_dir: bool,
    size: u64,
    modified_unix: u64,
    tag: Option<FileTag>,
    q: &SearchQuery,
    now_secs: u64,
) -> bool {
    if !q.exts.is_empty() {
        if is_dir {
            return false;
        }
        if !q.exts.iter().any(|x| x == ext) {
            return false;
        }
    }

    if !q.kinds.is_empty() {
        let kind = if is_dir {
            FileKind::Folder
        } else {
            classify_ext_lower(ext)
        };
        if !q.kinds.contains(&kind) {
            return false;
        }
    }

    if let Some((op, target)) = q.size_filter {
        if is_dir {
            return false;
        }
        let ok = match op {
            SizeOp::Gt => size > target,
            SizeOp::Lt => size < target,
            SizeOp::Ge => size >= target,
            SizeOp::Le => size <= target,
        };
        if !ok {
            return false;
        }
    }

    if let Some(window) = q.modified_within_secs {
        if now_secs.saturating_sub(modified_unix) > window {
            return false;
        }
    }

    if let Some(req_tag) = q.tag_filter {
        if tag != Some(req_tag) {
            return false;
        }
    }

    true
}

fn find_ascii_ci(hay: &[u8], needle_lower: &[u8]) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if hay.len() < needle_lower.len() {
        return false;
    }
    let first = needle_lower[0];
    let limit = hay.len() - needle_lower.len();
    let mut i = 0;
    while i <= limit {
        if hay[i].to_ascii_lowercase() == first {
            let mut matched = true;
            for j in 1..needle_lower.len() {
                if hay[i + j].to_ascii_lowercase() != needle_lower[j] {
                    matched = false;
                    break;
                }
            }
            if matched {
                return true;
            }
        }
        i += 1;
    }
    false
}

pub fn contains_text_in_file(path: &Path, file_size: u64, needle_lower: &[u8]) -> bool {
    use std::io::Read;
    if file_size > 4 * 1024 * 1024 || needle_lower.is_empty() {
        return false;
    }
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut buf = [0u8; 64 * 1024];
    let overlap = needle_lower.len().saturating_sub(1).min(4096);
    let mut carry = Vec::with_capacity(overlap);
    let mut combined = Vec::with_capacity(overlap + buf.len());
    let mut first_chunk = true;
    loop {
        let Ok(n) = file.read(&mut buf) else {
            return false;
        };
        if n == 0 {
            return false;
        }
        let chunk = &buf[..n];
        if first_chunk {
            first_chunk = false;
            if chunk.iter().take(512).any(|&b| b == 0) {
                return false;
            }
        }
        if carry.is_empty() {
            if find_ascii_ci(chunk, needle_lower) {
                return true;
            }
        } else {
            combined.clear();
            combined.extend_from_slice(&carry);
            combined.extend_from_slice(chunk);
            if find_ascii_ci(&combined, needle_lower) {
                return true;
            }
        }
        if overlap > 0 {
            carry.clear();
            let start = n.saturating_sub(overlap);
            carry.extend_from_slice(&chunk[start..]);
        }
    }
}

fn should_skip_search_dir(name: &str, multi_root: bool) -> bool {
    if name.eq_ignore_ascii_case(".git")
        || name.eq_ignore_ascii_case("node_modules")
    {
        return true;
    }
    if multi_root {
        return name.eq_ignore_ascii_case("$recycle.bin")
            || name.eq_ignore_ascii_case("system volume information")
            || name.eq_ignore_ascii_case("winsxs")
            || name.eq_ignore_ascii_case("$windows.~bt")
            || name.eq_ignore_ascii_case("$windows.~ws")
            || name.eq_ignore_ascii_case("recovery")
            || name.eq_ignore_ascii_case("installer")
            || name.eq_ignore_ascii_case("servicing")
            || name.eq_ignore_ascii_case("softwaredistribution")
            || name.eq_ignore_ascii_case("assembly")
            || name.eq_ignore_ascii_case("cache")
            || name.eq_ignore_ascii_case("cachestorage")
            || name.eq_ignore_ascii_case("code cache")
            || name.eq_ignore_ascii_case("gpucache")
            || name.eq_ignore_ascii_case("dawncache")
            || name.eq_ignore_ascii_case("grshadercache")
            || name.eq_ignore_ascii_case("crashdumps")
            || name.eq_ignore_ascii_case(".cargo")
            || name.eq_ignore_ascii_case(".rustup")
            || name.eq_ignore_ascii_case(".gradle")
            || name.eq_ignore_ascii_case(".m2")
            || name.eq_ignore_ascii_case(".nuget")
            || name.eq_ignore_ascii_case(".bun")
            || name.eq_ignore_ascii_case(".gemini")
            || name.eq_ignore_ascii_case(".codex")
            || name.eq_ignore_ascii_case(".duskbot")
            || name.eq_ignore_ascii_case(".eigent")
            || name.eq_ignore_ascii_case(".cache")
            || name.eq_ignore_ascii_case("npm-cache")
            || name.eq_ignore_ascii_case("pnpm-cache")
            || name.eq_ignore_ascii_case("mozilla-build");
    }
    false
}

fn should_skip_target_inner(parent_dir: &str, name: &str) -> bool {
    let is_skip = name.eq_ignore_ascii_case("deps")
        || name.eq_ignore_ascii_case("incremental")
        || name.eq_ignore_ascii_case(".fingerprint")
        || name.eq_ignore_ascii_case("build")
        || name.eq_ignore_ascii_case("examples")
        || name.eq_ignore_ascii_case("tmp");
    if !is_skip {
        return false;
    }
    parent_dir
        .split(['\\', '/'])
        .any(|seg| seg.eq_ignore_ascii_case("target"))
}

pub(crate) fn recv_debounced<T>(
    rx: &crossbeam_channel::Receiver<T>,
    delay: std::time::Duration,
) -> Option<T> {
    let mut latest = rx.recv().ok()?;
    let mut deadline = std::time::Instant::now() + delay;
    loop {
        while let Ok(newer) = rx.try_recv() {
            latest = newer;
            deadline = std::time::Instant::now() + delay;
        }
        let rem = deadline.saturating_duration_since(std::time::Instant::now());
        if rem.is_zero() {
            break;
        }
        match rx.recv_timeout(rem) {
            Ok(newer) => {
                latest = newer;
                deadline = std::time::Instant::now() + delay;
            }
            Err(_) => break,
        }
    }
    while let Ok(newer) = rx.try_recv() {
        latest = newer;
    }
    Some(latest)
}

#[inline]
fn find_subslice_bytes(hay: &[u8], needle: &[u8]) -> bool {
    let nlen = needle.len();
    if nlen == 0 {
        return true;
    }
    if hay.len() < nlen {
        return false;
    }
    if nlen == 1 {
        return hay.contains(&needle[0]);
    }
    let first = needle[0];
    let last_idx = nlen - 1;
    let last = needle[last_idx];
    let limit = hay.len() - nlen;
    let mut i = 0usize;
    while i <= limit {
        if hay[i] == first && hay[i + last_idx] == last {
            if nlen == 2 || hay[i + 1..i + last_idx] == needle[1..last_idx] {
                return true;
            }
        }
        i += 1;
    }
    false
}

#[inline]
fn contains_u16_ascii_ci(hay: &[u16], needle_lower_ascii: &[u8]) -> bool {
    let nlen = needle_lower_ascii.len();
    if nlen == 0 {
        return true;
    }
    if hay.len() < nlen {
        return false;
    }
    let first = needle_lower_ascii[0];
    let last_idx = nlen - 1;
    let last = needle_lower_ascii[last_idx];
    let limit = hay.len() - nlen;
    let mut i = 0usize;
    while i <= limit {
        let c0 = hay[i];
        let cl = hay[i + last_idx];
        if c0 < 128
            && (c0 as u8).to_ascii_lowercase() == first
            && cl < 128
            && (cl as u8).to_ascii_lowercase() == last
        {
            let mut ok = true;
            for j in 1..last_idx {
                let cj = hay[i + j];
                if cj >= 128 || (cj as u8).to_ascii_lowercase() != needle_lower_ascii[j] {
                    ok = false;
                    break;
                }
            }
            if ok {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn wildcard_match_bytes_ci(hay_lower: &[u8], pat_lower: &[u8]) -> bool {
    let (mut hi, mut pi) = (0usize, 0usize);
    let (mut star_p, mut match_h) = (None::<usize>, 0usize);
    while hi < hay_lower.len() {
        if pi < pat_lower.len() && (pat_lower[pi] == b'?' || pat_lower[pi] == hay_lower[hi]) {
            hi += 1;
            pi += 1;
        } else if pi < pat_lower.len() && pat_lower[pi] == b'*' {
            star_p = Some(pi);
            match_h = hi;
            pi += 1;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            match_h += 1;
            hi = match_h;
        } else {
            return false;
        }
    }
    while pi < pat_lower.len() && pat_lower[pi] == b'*' {
        pi += 1;
    }
    pi == pat_lower.len()
}

pub fn tokenize_text(text: &str) -> Vec<String> {
    text.trim()
        .split_whitespace()
        .map(|s| s.to_ascii_lowercase())
        .collect()
}

pub fn matches_name_tokens(name_lower: &str, tokens: &[String]) -> bool {
    let bytes = name_lower.as_bytes();
    tokens.iter().all(|t| {
        if t.contains('*') || t.contains('?') {
            wildcard_match_bytes_ci(bytes, t.as_bytes())
        } else {
            name_lower.contains(t.as_str())
        }
    })
}

pub fn matches_name(name: &str, q: &SearchQuery) -> bool {
    if let Some(ref re) = q.regex_pat {
        if !re.is_match(name) {
            return false;
        }
    }
    let tokens = tokenize_text(&q.text);
    if tokens.is_empty() {
        return true;
    }
    matches_name_tokens(&name.to_ascii_lowercase(), &tokens)
}

pub fn is_pc_search_roots(roots: &[PathBuf]) -> bool {
    roots.len() > 1 || (!roots.is_empty() && roots.iter().all(|r| r.parent().is_none()))
}

pub fn merge_search_results(
    seeded: &[super::FileEntry],
    walked: &[super::FileEntry],
    max_results: usize,
) -> Vec<super::FileEntry> {
    let mut out = Vec::with_capacity((seeded.len() + walked.len()).min(max_results));
    let mut seen = std::collections::HashSet::with_capacity(seeded.len() + walked.len());
    for e in seeded {
        if out.len() >= max_results {
            break;
        }
        let key = e.path.to_string_lossy().to_ascii_lowercase();
        if seen.insert(key) {
            out.push(e.clone());
        }
    }
    for e in walked {
        if out.len() >= max_results {
            break;
        }
        let key = e.path.to_string_lossy().to_ascii_lowercase();
        if seen.insert(key) {
            out.push(e.clone());
        }
    }
    out
}

struct WalkItem {
    dir: String,
    root_idx: usize,
    recurse: bool,
    max_depth: u16,
}

struct WalkQueue {
    tiers: [std::collections::VecDeque<WalkItem>; 3],
    active: usize,
    waiting: usize,
    visited_dirs: usize,
    stopped: bool,
}

struct SeedSpec {
    tiers: [Vec<WalkItem>; 3],
}

fn build_seed_spec(roots: &[PathBuf], multi_root: bool, include_system_deep: bool) -> SeedSpec {
    let mut t0 = Vec::new();
    let mut t1 = Vec::new();
    let mut t2 = Vec::new();

    if !multi_root {
        for (ri, r) in roots.iter().enumerate() {
            if r.is_dir() {
                t0.push(WalkItem {
                    dir: r.to_string_lossy().into_owned(),
                    root_idx: ri,
                    recurse: true,
                    max_depth: 128,
                });
            }
        }
        return SeedSpec { tiers: [t0, t1, t2] };
    }

    let profile = std::env::var_os("USERPROFILE").map(PathBuf::from);
    for (ri, r) in roots.iter().enumerate() {
        if !r.is_dir() {
            continue;
        }
        t0.push(WalkItem {
            dir: r.to_string_lossy().into_owned(),
            root_idx: ri,
            recurse: false,
            max_depth: 0,
        });

        let is_profile_drive = profile.as_ref().map(|p| p.starts_with(r)).unwrap_or(false);
        if is_profile_drive {
            if let Some(ref prof) = profile {
                if prof.is_dir() {
                    if let Ok(rd) = std::fs::read_dir(prof) {
                        for entry in rd.flatten() {
                            let Ok(ft) = entry.file_type() else {
                                continue;
                            };
                            if !ft.is_dir() || ft.is_symlink() {
                                continue;
                            }
                            let p = entry.path();
                            let name = entry.file_name().to_string_lossy().to_string();
                            if should_skip_search_dir(&name, true) {
                                continue;
                            }
                            let s = p.to_string_lossy().into_owned();
                            if name.eq_ignore_ascii_case("AppData") {
                                let local_progs = p.join("Local").join("Programs");
                                if local_progs.is_dir() {
                                    t1.push(WalkItem {
                                        dir: local_progs.to_string_lossy().into_owned(),
                                        root_idx: ri,
                                        recurse: true,
                                        max_depth: 6,
                                    });
                                }
                                let roaming = p.join("Roaming");
                                if roaming.is_dir() && include_system_deep {
                                    t2.push(WalkItem {
                                        dir: roaming.to_string_lossy().into_owned(),
                                        root_idx: ri,
                                        recurse: true,
                                        max_depth: 5,
                                    });
                                }
                            } else if name.starts_with('.') {
                                if include_system_deep {
                                    t2.push(WalkItem {
                                        dir: s,
                                        root_idx: ri,
                                        recurse: true,
                                        max_depth: 6,
                                    });
                                }
                            } else {
                                t0.push(WalkItem {
                                    dir: s,
                                    root_idx: ri,
                                    recurse: true,
                                    max_depth: 48,
                                });
                            }
                        }
                    }
                }
            }
        }

        if let Ok(rd) = std::fs::read_dir(r) {
            for entry in rd.flatten() {
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if !ft.is_dir() || ft.is_symlink() {
                    continue;
                }
                let p = entry.path();
                let name = entry.file_name().to_string_lossy().to_string();
                if should_skip_search_dir(&name, true) {
                    continue;
                }
                let s = p.to_string_lossy().into_owned();
                if is_profile_drive && name.eq_ignore_ascii_case("Users") {
                    continue;
                }
                if name.eq_ignore_ascii_case("Program Files") || name.eq_ignore_ascii_case("Program Files (x86)") {
                    t1.push(WalkItem {
                        dir: s,
                        root_idx: ri,
                        recurse: true,
                        max_depth: if include_system_deep { 10 } else { 3 },
                    });
                } else if name.eq_ignore_ascii_case("Windows") {
                    if include_system_deep {
                        t2.push(WalkItem {
                            dir: s,
                            root_idx: ri,
                            recurse: true,
                            max_depth: 4,
                        });
                    }
                } else if name.eq_ignore_ascii_case("ProgramData") {
                    if include_system_deep {
                        t2.push(WalkItem {
                            dir: s,
                            root_idx: ri,
                            recurse: true,
                            max_depth: 5,
                        });
                    }
                } else if !is_profile_drive {
                    t0.push(WalkItem {
                        dir: s,
                        root_idx: ri,
                        recurse: true,
                        max_depth: 32,
                    });
                } else {
                    t1.push(WalkItem {
                        dir: s,
                        root_idx: ri,
                        recurse: true,
                        max_depth: 32,
                    });
                }
            }
        }
    }

    SeedSpec { tiers: [t0, t1, t2] }
}

fn pop_work_batch(
    lock: &parking_lot::Mutex<WalkQueue>,
    cv: &parking_lot::Condvar,
    out: &mut Vec<WalkItem>,
    max_dirs: usize,
) -> bool {
    let mut g = lock.lock();
    loop {
        if g.stopped || g.visited_dirs >= max_dirs {
            g.stopped = true;
            cv.notify_all();
            return false;
        }
        let mut popped = false;
        for tier in 0..3 {
            while out.len() < 4 {
                if let Some(item) = g.tiers[tier].pop_front() {
                    out.push(item);
                    popped = true;
                } else {
                    break;
                }
            }
            if !out.is_empty() {
                break;
            }
        }
        if popped {
            g.active += 1;
            g.visited_dirs += out.len();
            return true;
        }
        if g.active == 0 {
            g.stopped = true;
            if g.waiting > 0 {
                cv.notify_all();
            }
            return false;
        }
        g.waiting += 1;
        cv.wait(&mut g);
        g.waiting = g.waiting.saturating_sub(1);
    }
}

fn finish_work_batch(
    lock: &parking_lot::Mutex<WalkQueue>,
    cv: &parking_lot::Condvar,
    new_dirs: &mut [Vec<WalkItem>; 3],
    stop_now: bool,
) {
    let mut g = lock.lock();
    g.active = g.active.saturating_sub(1);
    let mut added = 0usize;
    if stop_now {
        g.stopped = true;
    } else if !g.stopped {
        for tier in 0..3 {
            added += new_dirs[tier].len();
            for item in new_dirs[tier].drain(..) {
                g.tiers[tier].push_back(item);
            }
        }
    } else {
        for t in new_dirs.iter_mut() {
            t.clear();
        }
    }
    if g.stopped || g.active == 0 {
        if g.waiting > 0 {
            cv.notify_all();
        }
    } else if g.waiting > 0 && added > 0 {
        if added > 1 {
            cv.notify_all();
        } else {
            cv.notify_one();
        }
    }
}

#[derive(Clone, Copy)]
struct IndexEntry {
    dir_idx: u32,
    name_off: u32,
    name_len: u16,
    ext_len: u16,
    size: u64,
    modified_unix: u64,
    attrs: u32,
}

struct IndexShard {
    dirs: Vec<String>,
    names: Vec<u8>,
    lower_names: Vec<u8>,
    items: Vec<IndexEntry>,
}

impl IndexShard {
    fn new() -> Self {
        Self {
            dirs: Vec::with_capacity(512),
            names: Vec::with_capacity(64 * 1024),
            lower_names: Vec::with_capacity(64 * 1024),
            items: Vec::with_capacity(4096),
        }
    }
}

pub struct PcSearchIndex {
    dirs: Vec<String>,
    dirs_lower: Vec<String>,
    names: Vec<u8>,
    lower_names: Vec<u8>,
    items: Vec<IndexEntry>,
    dead_entries: HashSet<u32>,
    pub complete: bool,
    pub built_at: std::time::Instant,
}

fn normalize_dir_key(dir: &Path) -> (String, String) {
    let raw = dir.to_string_lossy();
    let trimmed = raw.trim_end_matches(['\\', '/']);
    let clean = if trimmed.len() == 2 && trimmed.as_bytes()[1] == b':' {
        format!("{trimmed}\\")
    } else if trimmed.is_empty() {
        raw.into_owned()
    } else {
        trimmed.to_string()
    };
    let lower = clean.to_ascii_lowercase();
    (clean, lower)
}

fn compute_ext_len(name_bytes: &[u8], is_dir: bool) -> u16 {
    if is_dir {
        return 0;
    }
    if let Some(dot) = name_bytes.iter().rposition(|&b| b == b'.') {
        if dot > 0 && dot + 1 < name_bytes.len() {
            return (name_bytes.len() - dot - 1) as u16;
        }
    }
    0
}

fn open_volume_handle(drive_letter: char) -> Option<windows::Win32::Foundation::HANDLE> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, GENERIC_READ, INVALID_HANDLE_VALUE};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        OPEN_EXISTING,
    };
    use windows::core::PCWSTR;

    if !drive_letter.is_ascii_alphabetic() {
        return None;
    }
    let drive = drive_letter.to_ascii_uppercase();
    let vol = format!("\\\\.\\{drive}:");
    let wide: Vec<u16> = OsStr::new(&vol).encode_wide().chain(Some(0)).collect();
    unsafe {
        match CreateFileW(
            PCWSTR(wide.as_ptr()),
            GENERIC_READ.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        ) {
            Ok(h) if h != INVALID_HANDLE_VALUE => Some(h),
            Err(e) if e.code() == ERROR_ACCESS_DENIED.into() => None,
            _ => None,
        }
    }
}

struct HandleCloser(windows::Win32::Foundation::HANDLE);

impl Drop for HandleCloser {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

fn resolve_parent_dir_by_id(
    vol_handle: windows::Win32::Foundation::HANDLE,
    parent_frn: u64,
    cache: &mut HashMap<u64, Option<PathBuf>>,
) -> Option<PathBuf> {
    use windows::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_ID_DESCRIPTOR, FILE_ID_DESCRIPTOR_0,
        FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileIdType,
        GetFinalPathNameByHandleW, OpenFileById, VOLUME_NAME_DOS,
    };

    if let Some(cached) = cache.get(&parent_frn) {
        return cached.clone();
    }

    let desc = FILE_ID_DESCRIPTOR {
        dwSize: std::mem::size_of::<FILE_ID_DESCRIPTOR>() as u32,
        Type: FileIdType,
        Anonymous: FILE_ID_DESCRIPTOR_0 {
            FileId: parent_frn as i64,
        },
    };
    let resolved = unsafe {
        match OpenFileById(
            vol_handle,
            &desc,
            FILE_READ_ATTRIBUTES.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            FILE_FLAG_BACKUP_SEMANTICS,
        ) {
            Ok(h) => {
                let _guard = HandleCloser(h);
                let mut buf = vec![0u16; 520];
                let len = GetFinalPathNameByHandleW(h, &mut buf, VOLUME_NAME_DOS);
                if len == 0 {
                    None
                } else if (len as usize) >= buf.len() {
                    buf.resize(len as usize + 1, 0);
                    let len2 = GetFinalPathNameByHandleW(h, &mut buf, VOLUME_NAME_DOS);
                    if len2 == 0 || (len2 as usize) >= buf.len() {
                        None
                    } else {
                        Some(strip_dos_prefix(&String::from_utf16_lossy(&buf[..len2 as usize])))
                    }
                } else {
                    Some(strip_dos_prefix(&String::from_utf16_lossy(&buf[..len as usize])))
                }
            }
            Err(_) => None,
        }
    };
    cache.insert(parent_frn, resolved.clone());
    resolved
}

fn strip_dos_prefix(s: &str) -> PathBuf {
    if let Some(unc) = s.strip_prefix("\\\\?\\UNC\\") {
        PathBuf::from(format!("\\\\{unc}"))
    } else if let Some(rest) = s.strip_prefix("\\\\?\\") {
        PathBuf::from(rest)
    } else {
        PathBuf::from(s)
    }
}

impl PcSearchIndex {
    pub fn build(roots: &[PathBuf], deep: bool, cancel: &std::sync::atomic::AtomicBool) -> Option<Self> {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_ATTRIBUTE_SYSTEM, FIND_FIRST_EX_LARGE_FETCH, FindClose, FindExInfoBasic,
            FindExSearchNameMatch, FindFirstFileExW, FindNextFileW, WIN32_FIND_DATAW,
        };
        use windows::core::PCWSTR;

        let seed = build_seed_spec(roots, true, deep);
        let [t0, t1, t2] = seed.tiers;
        let q = WalkQueue {
            tiers: [t0.into(), t1.into(), t2.into()],
            active: 0,
            waiting: 0,
            visited_dirs: 0,
            stopped: false,
        };
        if q.tiers.iter().all(|t| t.is_empty()) {
            return None;
        }

        let max_dirs = if deep { 140_000 } else { 40_000 };
        let lock = parking_lot::Mutex::new(q);
        let cv = parking_lot::Condvar::new();
        let workers = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(1, 4);

        let mut shards = std::thread::scope(|scope| {
            let mut handles = Vec::with_capacity(workers);
            for _ in 0..workers {
                handles.push(scope.spawn(|| {
                    let mut shard = IndexShard::new();
                    let mut batch = Vec::with_capacity(4);
                    let mut new_dirs: [Vec<WalkItem>; 3] = [Vec::new(), Vec::new(), Vec::new()];
                    let mut pat_buf = String::with_capacity(260);
                    let mut wide_buf = Vec::<u16>::with_capacity(260);
                    let mut name_buf = String::with_capacity(128);

                    while pop_work_batch(&lock, &cv, &mut batch, max_dirs) {
                        let mut cancelled = cancel.load(Ordering::Relaxed);
                        if !cancelled {
                            for item in batch.drain(..) {
                                let dir_idx = shard.dirs.len() as u32;
                                shard.dirs.push(item.dir.clone());

                                pat_buf.clear();
                                pat_buf.push_str(&item.dir);
                                if !pat_buf.ends_with('\\') && !pat_buf.ends_with('/') {
                                    pat_buf.push('\\');
                                }
                                pat_buf.push('*');
                                wide_buf.clear();
                                wide_buf.extend(OsStr::new(&pat_buf).encode_wide());
                                wide_buf.push(0);

                                unsafe {
                                    let mut data = WIN32_FIND_DATAW::default();
                                    let Ok(handle) = FindFirstFileExW(
                                        PCWSTR(wide_buf.as_ptr()),
                                        FindExInfoBasic,
                                        &mut data as *mut _ as *mut _,
                                        FindExSearchNameMatch,
                                        None,
                                        FIND_FIRST_EX_LARGE_FETCH,
                                    ) else {
                                        continue;
                                    };
                                    if handle == INVALID_HANDLE_VALUE {
                                        continue;
                                    }

                                    loop {
                                        if cancel.load(Ordering::Relaxed) {
                                            cancelled = true;
                                            break;
                                        }
                                        let end = data
                                            .cFileName
                                            .iter()
                                            .position(|&c| c == 0)
                                            .unwrap_or(data.cFileName.len());
                                        let name_u16 = &data.cFileName[..end];
                                        let is_dot = (name_u16.len() == 1 && name_u16[0] == b'.' as u16)
                                            || (name_u16.len() == 2
                                                && name_u16[0] == b'.' as u16
                                                && name_u16[1] == b'.' as u16);
                                        if !is_dot {
                                            let attrs = data.dwFileAttributes;
                                            let is_hidden = (attrs
                                                & (FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0))
                                                != 0;
                                            if !is_hidden {
                                                let is_dir = (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
                                                let is_reparse =
                                                    (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0;

                                                name_buf.clear();
                                                for ch in std::char::decode_utf16(name_u16.iter().copied()) {
                                                    name_buf.push(ch.unwrap_or('\u{FFFD}'));
                                                }
                                                let nb = name_buf.as_bytes();
                                                if nb.len() <= u16::MAX as usize
                                                    && shard.names.len() + nb.len() <= u32::MAX as usize
                                                {
                                                    let name_off = shard.names.len() as u32;
                                                    let name_len = nb.len() as u16;
                                                    shard.names.extend_from_slice(nb);
                                                    for &b in nb {
                                                        shard.lower_names.push(b.to_ascii_lowercase());
                                                    }
                                                    let ext_len = if is_dir {
                                                        0u16
                                                    } else if let Some(dot) = nb.iter().rposition(|&b| b == b'.') {
                                                        if dot > 0 && dot + 1 < nb.len() {
                                                            (nb.len() - dot - 1) as u16
                                                        } else {
                                                            0u16
                                                        }
                                                    } else {
                                                        0u16
                                                    };

                                                    let size = if is_dir {
                                                        0
                                                    } else {
                                                        ((data.nFileSizeHigh as u64) << 32)
                                                            | (data.nFileSizeLow as u64)
                                                    };
                                                    let modified_unix =
                                                        super::filetime_to_unix(data.ftLastWriteTime);

                                                    shard.items.push(IndexEntry {
                                                        dir_idx,
                                                        name_off,
                                                        name_len,
                                                        ext_len,
                                                        size,
                                                        modified_unix,
                                                        attrs,
                                                    });

                                                    if is_dir
                                                        && item.recurse
                                                        && item.max_depth > 0
                                                        && !is_reparse
                                                        && !should_skip_search_dir(&name_buf, true)
                                                        && !should_skip_target_inner(&item.dir, &name_buf)
                                                    {
                                                        let mut next_dir = String::with_capacity(
                                                            item.dir.len() + 1 + name_buf.len(),
                                                        );
                                                        next_dir.push_str(&item.dir);
                                                        if !next_dir.ends_with('\\') && !next_dir.ends_with('/') {
                                                            next_dir.push('\\');
                                                        }
                                                        next_dir.push_str(&name_buf);
                                                        let tier = if item.root_idx == 0
                                                            && next_dir.len() > 260
                                                        {
                                                            2
                                                        } else {
                                                            1
                                                        };
                                                        new_dirs[tier].push(WalkItem {
                                                            dir: next_dir,
                                                            root_idx: item.root_idx,
                                                            recurse: true,
                                                            max_depth: item.max_depth - 1,
                                                        });
                                                    }
                                                }
                                            }
                                        }
                                        if FindNextFileW(handle, &mut data).is_err() {
                                            break;
                                        }
                                    }
                                    let _ = FindClose(handle);
                                }
                                if cancelled {
                                    break;
                                }
                            }
                        } else {
                            batch.clear();
                        }
                        finish_work_batch(&lock, &cv, &mut new_dirs, cancelled);
                    }
                    shard
                }));
            }
            handles.into_iter().filter_map(|h| h.join().ok()).collect::<Vec<_>>()
        });

        if cancel.load(Ordering::Relaxed) {
            return None;
        }

        let total_dirs: usize = shards.iter().map(|s| s.dirs.len()).sum();
        let total_items: usize = shards.iter().map(|s| s.items.len()).sum();
        let total_bytes: usize = shards.iter().map(|s| s.names.len()).sum();

        let mut dirs = Vec::with_capacity(total_dirs);
        let mut dirs_lower = Vec::with_capacity(total_dirs);
        let mut names = Vec::with_capacity(total_bytes);
        let mut lower_names = Vec::with_capacity(total_bytes);
        let mut items = Vec::with_capacity(total_items);

        for mut s in shards.drain(..) {
            let Ok(dir_base) = u32::try_from(dirs.len()) else {
                return None;
            };
            let Ok(name_base) = u32::try_from(names.len()) else {
                return None;
            };
            for d in s.dirs.drain(..) {
                dirs_lower.push(d.to_ascii_lowercase());
                dirs.push(d);
            }
            names.extend_from_slice(&s.names);
            s.names = Vec::new();
            lower_names.extend_from_slice(&s.lower_names);
            s.lower_names = Vec::new();
            for mut it in s.items.drain(..) {
                it.dir_idx = it.dir_idx.checked_add(dir_base)?;
                it.name_off = it.name_off.checked_add(name_base)?;
                items.push(it);
            }
        }
        drop(shards);

        Some(Self {
            dirs,
            dirs_lower,
            names,
            lower_names,
            items,
            dead_entries: HashSet::new(),
            complete: deep,
            built_at: std::time::Instant::now(),
        })
    }

    pub fn insert_or_replace_dir_entries(
        &mut self,
        dir: &Path,
        entries: &[(String, bool, u64, u64)],
    ) {
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY;

        let (dir_clean, dir_lower) = normalize_dir_key(dir);
        let dir_idx = if let Some(pos) = self.dirs_lower.iter().position(|d| d == &dir_lower) {
            let idx = pos as u32;
            for (i, it) in self.items.iter().enumerate() {
                if it.dir_idx == idx {
                    self.dead_entries.insert(i as u32);
                }
            }
            idx
        } else {
            let Ok(idx) = u32::try_from(self.dirs.len()) else {
                return;
            };
            self.dirs.push(dir_clean);
            self.dirs_lower.push(dir_lower);
            idx
        };

        for (name, is_dir, size, modified_unix) in entries {
            let nb = name.as_bytes();
            if nb.is_empty() || nb.len() > u16::MAX as usize {
                continue;
            }
            if self.names.len() + nb.len() > u32::MAX as usize
                || self.items.len() >= u32::MAX as usize
            {
                break;
            }
            let name_off = self.names.len() as u32;
            let name_len = nb.len() as u16;
            self.names.extend_from_slice(nb);
            for &b in nb {
                self.lower_names.push(b.to_ascii_lowercase());
            }
            let ext_len = compute_ext_len(nb, *is_dir);
            let attrs = if *is_dir {
                FILE_ATTRIBUTE_DIRECTORY.0
            } else {
                0x20u32
            };
            self.items.push(IndexEntry {
                dir_idx,
                name_off,
                name_len,
                ext_len,
                size: if *is_dir { 0 } else { *size },
                modified_unix: *modified_unix,
                attrs,
            });
        }
    }

    pub fn upsert_path(&mut self, path: &Path, is_dir: bool, size: u64, modified_unix: u64) {
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY;

        let Some(parent) = path.parent() else {
            return;
        };
        let Some(name_os) = path.file_name() else {
            return;
        };
        let name = name_os.to_string_lossy();
        let nb = name.as_bytes();
        if nb.is_empty() || nb.len() > u16::MAX as usize {
            return;
        }
        let (dir_clean, dir_lower) = normalize_dir_key(parent);
        let name_lower = name.to_ascii_lowercase();
        let dir_idx = if let Some(pos) = self.dirs_lower.iter().position(|d| d == &dir_lower) {
            let idx = pos as u32;
            let target = name_lower.as_bytes();
            for (i, it) in self.items.iter().enumerate() {
                if it.dir_idx == idx && !self.dead_entries.contains(&(i as u32)) {
                    let off = it.name_off as usize;
                    let len = it.name_len as usize;
                    if &self.lower_names[off..off + len] == target {
                        self.dead_entries.insert(i as u32);
                    }
                }
            }
            idx
        } else {
            let Ok(idx) = u32::try_from(self.dirs.len()) else {
                return;
            };
            self.dirs.push(dir_clean);
            self.dirs_lower.push(dir_lower);
            idx
        };

        if self.names.len() + nb.len() > u32::MAX as usize
            || self.items.len() >= u32::MAX as usize
        {
            return;
        }
        let name_off = self.names.len() as u32;
        let name_len = nb.len() as u16;
        self.names.extend_from_slice(nb);
        self.lower_names.extend_from_slice(name_lower.as_bytes());
        let ext_len = compute_ext_len(nb, is_dir);
        let attrs = if is_dir {
            FILE_ATTRIBUTE_DIRECTORY.0
        } else {
            0x20u32
        };
        self.items.push(IndexEntry {
            dir_idx,
            name_off,
            name_len,
            ext_len,
            size: if is_dir { 0 } else { size },
            modified_unix,
            attrs,
        });
    }

    pub fn remove_paths(&mut self, paths: &[PathBuf]) {
        if paths.is_empty() {
            return;
        }
        let mut dir_lookup: HashMap<&str, u32> = HashMap::with_capacity(self.dirs_lower.len().min(4096));
        for (i, d) in self.dirs_lower.iter().enumerate() {
            dir_lookup.insert(d.as_str(), i as u32);
        }
        let mut targets: Vec<(u32, String)> = Vec::new();
        let mut deleted_dirs: Vec<(String, String)> = Vec::new();

        for p in paths {
            let (_, full_lower) = normalize_dir_key(p);
            if dir_lookup.contains_key(full_lower.as_str()) {
                let slash = if full_lower.ends_with('\\') {
                    full_lower.clone()
                } else {
                    format!("{full_lower}\\")
                };
                deleted_dirs.push((full_lower, slash));
            }
            if let (Some(parent), Some(name)) = (p.parent(), p.file_name()) {
                let (_, p_low) = normalize_dir_key(parent);
                if let Some(&dir_idx) = dir_lookup.get(p_low.as_str()) {
                    targets.push((dir_idx, name.to_string_lossy().to_ascii_lowercase()));
                }
            }
        }

        if targets.is_empty() && deleted_dirs.is_empty() {
            return;
        }

        let mut dead_dir_idxs: HashSet<u32> = HashSet::new();
        if !deleted_dirs.is_empty() {
            for (i, d) in self.dirs_lower.iter().enumerate() {
                if deleted_dirs.iter().any(|(base, slash)| d == base || d.starts_with(slash)) {
                    dead_dir_idxs.insert(i as u32);
                }
            }
        }

        let mut by_dir: HashMap<u32, Vec<Vec<u8>>> = HashMap::new();
        for (didx, nlow) in targets {
            by_dir.entry(didx).or_default().push(nlow.into_bytes());
        }

        for (i, it) in self.items.iter().enumerate() {
            if self.dead_entries.contains(&(i as u32)) {
                continue;
            }
            if dead_dir_idxs.contains(&it.dir_idx) {
                self.dead_entries.insert(i as u32);
                continue;
            }
            if let Some(names) = by_dir.get(&it.dir_idx) {
                let off = it.name_off as usize;
                let len = it.name_len as usize;
                let slice = &self.lower_names[off..off + len];
                if names.iter().any(|n| n.as_slice() == slice) {
                    self.dead_entries.insert(i as u32);
                }
            }
        }
    }

    pub fn query_usn_journal_cursor(drive_letter: char) -> Option<(u64, i64)> {
        use windows::Win32::System::IO::DeviceIoControl;
        use windows::Win32::System::Ioctl::{FSCTL_QUERY_USN_JOURNAL, USN_JOURNAL_DATA_V0};

        let handle = open_volume_handle(drive_letter)?;
        let _guard = HandleCloser(handle);
        let mut journal = USN_JOURNAL_DATA_V0::default();
        let mut bytes_returned = 0u32;
        unsafe {
            DeviceIoControl(
                handle,
                FSCTL_QUERY_USN_JOURNAL,
                None,
                0,
                Some(&mut journal as *mut _ as *mut core::ffi::c_void),
                std::mem::size_of::<USN_JOURNAL_DATA_V0>() as u32,
                Some(&mut bytes_returned),
                None,
            )
            .ok()?;
        }
        Some((journal.UsnJournalID, journal.NextUsn))
    }

    pub fn read_usn_journal_deltas(
        drive_letter: char,
        journal_id: u64,
        next_usn: i64,
    ) -> Option<(i64, Vec<PathBuf>, Vec<PathBuf>)> {
        use windows::Win32::System::IO::DeviceIoControl;
        use windows::Win32::System::Ioctl::{
            FSCTL_READ_USN_JOURNAL, READ_USN_JOURNAL_DATA_V0, USN_REASON_BASIC_INFO_CHANGE,
            USN_REASON_DATA_EXTEND, USN_REASON_DATA_OVERWRITE, USN_REASON_DATA_TRUNCATION,
            USN_REASON_FILE_CREATE, USN_REASON_FILE_DELETE, USN_REASON_RENAME_NEW_NAME,
            USN_REASON_RENAME_OLD_NAME, USN_RECORD_COMMON_HEADER, USN_RECORD_V2,
        };

        let handle = open_volume_handle(drive_letter)?;
        let _guard = HandleCloser(handle);

        let mut read_data = READ_USN_JOURNAL_DATA_V0 {
            StartUsn: next_usn,
            ReasonMask: USN_REASON_FILE_CREATE
                | USN_REASON_FILE_DELETE
                | USN_REASON_RENAME_NEW_NAME
                | USN_REASON_RENAME_OLD_NAME
                | USN_REASON_DATA_OVERWRITE
                | USN_REASON_DATA_EXTEND
                | USN_REASON_DATA_TRUNCATION
                | USN_REASON_BASIC_INFO_CHANGE,
            ReturnOnlyOnClose: 0,
            Timeout: 0,
            BytesToWaitFor: 0,
            UsnJournalID: journal_id,
        };

        let mut buf = vec![0u8; 64 * 1024];
        let mut dir_cache: HashMap<u64, Option<PathBuf>> = HashMap::new();
        let mut updated = Vec::new();
        let mut deleted = Vec::new();
        let mut cur_usn = next_usn;

        for page in 0..64 {
            let mut bytes_returned = 0u32;
            let io_res = unsafe {
                DeviceIoControl(
                    handle,
                    FSCTL_READ_USN_JOURNAL,
                    Some(&read_data as *const _ as *const core::ffi::c_void),
                    std::mem::size_of::<READ_USN_JOURNAL_DATA_V0>() as u32,
                    Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
                    buf.len() as u32,
                    Some(&mut bytes_returned),
                    None,
                )
            };
            if io_res.is_err() {
                if page == 0 {
                    return None;
                }
                break;
            }
            if (bytes_returned as usize) < 8 {
                break;
            }
            let batch_next_usn = i64::from_le_bytes(buf[0..8].try_into().ok()?);
            cur_usn = batch_next_usn;
            if (bytes_returned as usize) <= 8 {
                break;
            }

            let mut offset = 8usize;
            let limit = bytes_returned as usize;
            while offset + std::mem::size_of::<USN_RECORD_COMMON_HEADER>() <= limit {
                let hdr = unsafe {
                    std::ptr::read_unaligned(buf.as_ptr().add(offset) as *const USN_RECORD_COMMON_HEADER)
                };
                let rec_len = hdr.RecordLength as usize;
                if rec_len == 0 || offset + rec_len > limit {
                    break;
                }
                if hdr.MajorVersion == 2 && rec_len >= std::mem::size_of::<USN_RECORD_V2>() {
                    let rec = unsafe {
                        std::ptr::read_unaligned(buf.as_ptr().add(offset) as *const USN_RECORD_V2)
                    };
                    let fn_off = rec.FileNameOffset as usize;
                    let fn_len = rec.FileNameLength as usize;
                    if fn_off + fn_len <= rec_len && (fn_len % 2) == 0 && fn_len > 0 {
                        let name_bytes = &buf[offset + fn_off..offset + fn_off + fn_len];
                        let mut u16_buf = Vec::with_capacity(fn_len / 2);
                        for chunk in name_bytes.chunks_exact(2) {
                            u16_buf.push(u16::from_le_bytes([chunk[0], chunk[1]]));
                        }
                        let file_name = String::from_utf16_lossy(&u16_buf);
                        if let Some(parent_dir) =
                            resolve_parent_dir_by_id(handle, rec.ParentFileReferenceNumber, &mut dir_cache)
                        {
                            let full_path = parent_dir.join(&file_name);
                            if (rec.Reason & (USN_REASON_FILE_DELETE | USN_REASON_RENAME_OLD_NAME)) != 0 {
                                deleted.push(full_path);
                            } else {
                                updated.push(full_path);
                            }
                        }
                    }
                }
                offset += rec_len;
            }

            if batch_next_usn <= read_data.StartUsn {
                break;
            }
            read_data.StartUsn = batch_next_usn;
        }

        Some((cur_usn, updated, deleted))
    }

    pub fn stats(&self) -> (usize, usize, usize) {
        let mem = self.dirs.capacity() * std::mem::size_of::<String>() * 2
            + self.dirs.iter().map(|s| s.capacity() * 2).sum::<usize>()
            + self.names.capacity()
            + self.lower_names.capacity()
            + self.items.capacity() * std::mem::size_of::<IndexEntry>();
        (self.dirs.len(), self.items.len(), mem)
    }

    pub fn query(
        &self,
        roots: &[PathBuf],
        multi_root: bool,
        q: &SearchQuery,
        max_results: usize,
        gen_id: u64,
        current_gen: &AtomicU64,
    ) -> Vec<super::FileEntry> {
        use windows::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        };

        if max_results == 0 || !q.contains.is_none() {
            return Vec::new();
        }

        let scope_mask: Option<Vec<bool>> = if !roots.is_empty() && !roots.iter().all(|r| r.parent().is_none()) {
            let scopes: Vec<(String, String)> = roots
                .iter()
                .map(|r| {
                    let s = r
                        .to_string_lossy()
                        .trim_end_matches(['\\', '/'])
                        .to_ascii_lowercase();
                    let slash = format!("{s}\\");
                    (s, slash)
                })
                .collect();
            Some(
                self.dirs_lower
                    .iter()
                    .map(|d| scopes.iter().any(|(s, slash)| d == s || d.starts_with(slash)))
                    .collect(),
            )
        } else {
            None
        };

        let text_tokens = tokenize_text(&q.text);
        let single_has_wild =
            text_tokens.len() == 1 && (text_tokens[0].contains('*') || text_tokens[0].contains('?'));
        let single_needle: Option<&[u8]> =
            if text_tokens.len() == 1 && !single_has_wild && text_tokens[0].is_ascii() {
                Some(text_tokens[0].as_bytes())
            } else {
                None
            };
        let single_glob: Option<&[u8]> =
            if single_has_wild && text_tokens[0].is_ascii() {
                Some(text_tokens[0].as_bytes())
            } else {
                None
            };

        let now = now_unix_secs();
        let (ny, nm, nd, _, _, _) = super::format_local_date_parts(now);
        let now_day = super::civil_days(ny as i32, nm as u32, nd as u32);
        let single_root = if !multi_root && roots.len() == 1 {
            Some(roots[0].as_path())
        } else {
            None
        };

        let mut exact_hits: Vec<usize> = Vec::new();
        let mut prefix_hits: Vec<usize> = Vec::new();
        let mut sub_hits: Vec<usize> = Vec::new();

        for (idx, it) in self.items.iter().enumerate() {
            if (idx & 1023) == 0 && current_gen.load(Ordering::Relaxed) != gen_id {
                break;
            }
            if !self.dead_entries.is_empty() && self.dead_entries.contains(&(idx as u32)) {
                continue;
            }
            if let Some(ref mask) = scope_mask {
                if !mask[it.dir_idx as usize] {
                    continue;
                }
            }
            let off = it.name_off as usize;
            let len = it.name_len as usize;
            let lower_slice = &self.lower_names[off..off + len];

            if let Some(ref re) = q.regex_pat {
                let name_str = String::from_utf8_lossy(&self.names[off..off + len]);
                if !re.is_match(&name_str) {
                    continue;
                }
            }

            let name_ok = if let Some(needle) = single_needle {
                find_subslice_bytes(lower_slice, needle)
            } else if let Some(glob) = single_glob {
                wildcard_match_bytes_ci(lower_slice, glob)
            } else if text_tokens.is_empty() {
                true
            } else {
                let lower_str = std::str::from_utf8(lower_slice).unwrap_or("");
                matches_name_tokens(lower_str, &text_tokens)
            };
            if !name_ok {
                continue;
            }

            let is_dir = (it.attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
            let ext_str = if !is_dir && it.ext_len > 0 {
                let es = off + len - it.ext_len as usize;
                std::str::from_utf8(&self.lower_names[es..off + len]).unwrap_or("")
            } else {
                ""
            };
            if !matches_filters("", ext_str, is_dir, it.size, it.modified_unix, None, q, now) {
                continue;
            }

            let bucket_rank = if let Some(needle) = single_needle {
                if lower_slice == needle {
                    0
                } else if lower_slice.starts_with(needle) {
                    1
                } else {
                    2
                }
            } else {
                2
            };
            match bucket_rank {
                0 => {
                    exact_hits.push(idx);
                    if exact_hits.len() >= max_results {
                        break;
                    }
                }
                1 => {
                    if exact_hits.len() + prefix_hits.len() < max_results {
                        prefix_hits.push(idx);
                    }
                }
                _ => {
                    if exact_hits.len() + prefix_hits.len() + sub_hits.len() < max_results {
                        sub_hits.push(idx);
                    }
                }
            }
        }

        let mut picked: Vec<usize> = Vec::with_capacity(max_results.min(
            exact_hits.len() + prefix_hits.len() + sub_hits.len(),
        ));
        picked.extend(exact_hits);
        for idx in prefix_hits {
            if picked.len() >= max_results {
                break;
            }
            picked.push(idx);
        }
        for idx in sub_hits {
            if picked.len() >= max_results {
                break;
            }
            picked.push(idx);
        }

        let mut results = Vec::with_capacity(picked.len());
        for idx in picked {
            let it = &self.items[idx];
            let off = it.name_off as usize;
            let len = it.name_len as usize;
            let is_dir = (it.attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
            let ext_str = if !is_dir && it.ext_len > 0 {
                let es = off + len - it.ext_len as usize;
                std::str::from_utf8(&self.lower_names[es..off + len]).unwrap_or("")
            } else {
                ""
            };
            let name = String::from_utf8_lossy(&self.names[off..off + len]).into_owned();
            let dir_str = &self.dirs[it.dir_idx as usize];
            let mut full_str = String::with_capacity(dir_str.len() + 1 + name.len());
            full_str.push_str(dir_str);
            if !full_str.ends_with('\\') && !full_str.ends_with('/') {
                full_str.push('\\');
            }
            full_str.push_str(&name);
            let full_path = PathBuf::from(&full_str);
            let display_rel = if let Some(r) = single_root {
                full_path
                    .strip_prefix(r)
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or(full_str)
            } else {
                full_str
            };
            let is_reparse = (it.attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0;
            let kind = if is_dir {
                FileKind::Folder
            } else {
                classify_ext_lower(ext_str)
            };
            results.push(super::FileEntry {
                name,
                path: full_path,
                display_rel,
                is_dir,
                is_hidden: false,
                is_reparse,
                size: it.size,
                modified_unix: it.modified_unix,
                modified_label: format_relative_time_with_day(it.modified_unix, now, now_day),
                size_label: if is_dir { String::new() } else { format_size(it.size) },
                kind,
                ext: ext_str.to_string(),
                tag: None,
                cloud_state: super::CloudSyncState::from_attrs(it.attrs),
            });
        }

        results
    }
}

pub fn recursive_search_roots_scoped(
    roots: &[PathBuf],
    pc_scope: bool,
    q: &SearchQuery,
    gen_id: u64,
    current_gen: &AtomicU64,
    max_results: usize,
    mut on_batch: impl FnMut(&[super::FileEntry]),
) -> Vec<super::FileEntry> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::sync::atomic::AtomicUsize;
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_ATTRIBUTE_SYSTEM, FIND_FIRST_EX_LARGE_FETCH, FindClose, FindExInfoBasic,
        FindExSearchNameMatch, FindFirstFileExW, FindNextFileW, WIN32_FIND_DATAW,
    };
    use windows::core::PCWSTR;

    let valid_roots: Vec<PathBuf> = roots.iter().filter(|r| r.is_dir()).cloned().collect();
    if valid_roots.is_empty() || max_results == 0 {
        return Vec::new();
    }

    let multi_root = valid_roots.len() > 1;
    let use_pc_tiering = pc_scope || multi_root;
    let max_dirs = if use_pc_tiering { 65_000usize } else { 60_000usize };
    let seed = build_seed_spec(&valid_roots, use_pc_tiering, true);

    let now = now_unix_secs();
    let (ny, nm, nd, _, _, _) = super::format_local_date_parts(now);
    let now_day = super::civil_days(ny as i32, nm as u32, nd as u32);

    let text_tokens = tokenize_text(&q.text);
    let fast_needle: Option<Vec<u8>> = if text_tokens.len() == 1
        && !text_tokens[0].contains('*')
        && !text_tokens[0].contains('?')
        && text_tokens[0].is_ascii()
    {
        Some(text_tokens[0].as_bytes().to_vec())
    } else {
        None
    };
    let needle_lower = q.contains.as_ref().map(|s| s.to_ascii_lowercase().into_bytes());

    let [t0, t1, t2] = seed.tiers;
    let lock = parking_lot::Mutex::new(WalkQueue {
        tiers: [t0.into(), t1.into(), t2.into()],
        active: 0,
        waiting: 0,
        visited_dirs: 0,
        stopped: false,
    });
    let cv = parking_lot::Condvar::new();
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 6);
    let sent_count = AtomicUsize::new(0);
    let stop_flag = AtomicBool::new(false);
    let (tx, rx) = crossbeam_channel::bounded::<super::FileEntry>(512);

    let mut results = Vec::new();
    let mut last_emit = Instant::now();
    let mut last_emit_len = 0usize;

    std::thread::scope(|scope| {
        for _ in 0..workers {
            let tx = tx.clone();
            let lock = &lock;
            let cv = &cv;
            let valid_roots = &valid_roots;
            let text_tokens = &text_tokens;
            let fast_needle = &fast_needle;
            let needle_lower = &needle_lower;
            let sent_count = &sent_count;
            let stop_flag = &stop_flag;
            scope.spawn(move || {
                let mut batch = Vec::with_capacity(4);
                let mut new_dirs: [Vec<WalkItem>; 3] = [Vec::new(), Vec::new(), Vec::new()];
                let mut pat_buf = String::with_capacity(260);
                let mut wide_buf = Vec::<u16>::with_capacity(260);

                while pop_work_batch(lock, cv, &mut batch, max_dirs) {
                    let mut stop_now = stop_flag.load(Ordering::Relaxed)
                        || current_gen.load(Ordering::Relaxed) != gen_id
                        || sent_count.load(Ordering::Relaxed) >= max_results;

                    if !stop_now {
                        for item in batch.drain(..) {
                            pat_buf.clear();
                            pat_buf.push_str(&item.dir);
                            if !pat_buf.ends_with('\\') && !pat_buf.ends_with('/') {
                                pat_buf.push('\\');
                            }
                            pat_buf.push('*');
                            wide_buf.clear();
                            wide_buf.extend(OsStr::new(&pat_buf).encode_wide());
                            wide_buf.push(0);

                            unsafe {
                                let mut data = WIN32_FIND_DATAW::default();
                                let Ok(handle) = FindFirstFileExW(
                                    PCWSTR(wide_buf.as_ptr()),
                                    FindExInfoBasic,
                                    &mut data as *mut _ as *mut _,
                                    FindExSearchNameMatch,
                                    None,
                                    FIND_FIRST_EX_LARGE_FETCH,
                                ) else {
                                    continue;
                                };
                                if handle == INVALID_HANDLE_VALUE {
                                    continue;
                                }

                                loop {
                                    if stop_flag.load(Ordering::Relaxed)
                                        || current_gen.load(Ordering::Relaxed) != gen_id
                                        || sent_count.load(Ordering::Relaxed) >= max_results
                                    {
                                        stop_now = true;
                                        break;
                                    }
                                    let end = data
                                        .cFileName
                                        .iter()
                                        .position(|&c| c == 0)
                                        .unwrap_or(data.cFileName.len());
                                    let name_u16 = &data.cFileName[..end];
                                    let is_dot = (name_u16.len() == 1 && name_u16[0] == b'.' as u16)
                                        || (name_u16.len() == 2
                                            && name_u16[0] == b'.' as u16
                                            && name_u16[1] == b'.' as u16);
                                    if !is_dot {
                                        let attrs = data.dwFileAttributes;
                                        let is_hidden =
                                            (attrs & (FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0)) != 0;
                                        if !is_hidden {
                                            let is_dir = (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
                                            let is_reparse =
                                                (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0;

                                            if is_dir {
                                                let name = String::from_utf16_lossy(name_u16);
                                                if item.recurse
                                                    && item.max_depth > 0
                                                    && !is_reparse
                                                    && !should_skip_search_dir(&name, use_pc_tiering)
                                                    && !should_skip_target_inner(&item.dir, &name)
                                                {
                                                    let mut next_dir = String::with_capacity(
                                                        item.dir.len() + 1 + name.len(),
                                                    );
                                                    next_dir.push_str(&item.dir);
                                                    if !next_dir.ends_with('\\') && !next_dir.ends_with('/') {
                                                        next_dir.push('\\');
                                                    }
                                                    next_dir.push_str(&name);
                                                    new_dirs[0].push(WalkItem {
                                                        dir: next_dir,
                                                        root_idx: item.root_idx,
                                                        recurse: true,
                                                        max_depth: item.max_depth - 1,
                                                    });
                                                }
                                                let fast_ok = match fast_needle {
                                                    Some(fn_bytes) => contains_u16_ascii_ci(name_u16, fn_bytes),
                                                    None => true,
                                                };
                                                if fast_ok {
                                                    let modified_unix =
                                                        super::filetime_to_unix(data.ftLastWriteTime);
                                                    if matches_filters(
                                                        &name,
                                                        "",
                                                        true,
                                                        0,
                                                        modified_unix,
                                                        None,
                                                        q,
                                                        now,
                                                    ) {
                                                        let pat_ok = if let Some(ref re) = q.regex_pat {
                                                            if !re.is_match(&name) {
                                                                false
                                                            } else if fast_needle.is_some() || text_tokens.is_empty() {
                                                                true
                                                            } else {
                                                                matches_name_tokens(
                                                                    &name.to_ascii_lowercase(),
                                                                    text_tokens,
                                                                )
                                                            }
                                                        } else if fast_needle.is_some()
                                                            || text_tokens.is_empty()
                                                        {
                                                            true
                                                        } else {
                                                            matches_name_tokens(
                                                                &name.to_ascii_lowercase(),
                                                                text_tokens,
                                                            )
                                                        };
                                                        if pat_ok && needle_lower.is_none() {
                                                            let full_path =
                                                                PathBuf::from(&item.dir).join(&name);
                                                            let display_rel = if multi_root {
                                                                full_path.to_string_lossy().to_string()
                                                            } else {
                                                                full_path
                                                                    .strip_prefix(&valid_roots[item.root_idx])
                                                                    .map(|p| p.to_string_lossy().to_string())
                                                                    .unwrap_or_else(|_| {
                                                                        full_path.to_string_lossy().to_string()
                                                                    })
                                                            };
                                                            let cloud_state =
                                                                super::CloudSyncState::from_attrs(attrs);
                                                            if sent_count.fetch_add(1, Ordering::Relaxed)
                                                                < max_results
                                                            {
                                                                if tx
                                                                    .send(super::FileEntry {
                                                                        name,
                                                                        path: full_path,
                                                                        display_rel,
                                                                        is_dir: true,
                                                                        is_hidden: false,
                                                                        is_reparse,
                                                                        size: 0,
                                                                        modified_unix,
                                                                        modified_label:
                                                                            format_relative_time_with_day(
                                                                                modified_unix,
                                                                                now,
                                                                                now_day,
                                                                            ),
                                                                        size_label: String::new(),
                                                                        kind: FileKind::Folder,
                                                                        ext: String::new(),
                                                                        tag: None,
                                                                        cloud_state,
                                                                    })
                                                                    .is_err()
                                                                {
                                                                    stop_now = true;
                                                                    break;
                                                                }
                                                            } else {
                                                                stop_now = true;
                                                                break;
                                                            }
                                                        }
                                                    }
                                                }
                                            } else {
                                                let fast_ok = match fast_needle {
                                                    Some(fn_bytes) => contains_u16_ascii_ci(name_u16, fn_bytes),
                                                    None => true,
                                                };
                                                if fast_ok {
                                                    let size = ((data.nFileSizeHigh as u64) << 32)
                                                        | (data.nFileSizeLow as u64);
                                                    let modified_unix =
                                                        super::filetime_to_unix(data.ftLastWriteTime);
                                                    let name = String::from_utf16_lossy(name_u16);
                                                    let ext = Path::new(&name)
                                                        .extension()
                                                        .and_then(|e| e.to_str())
                                                        .map(|s| s.to_ascii_lowercase())
                                                        .unwrap_or_default();

                                                    if matches_filters(
                                                        &name,
                                                        &ext,
                                                        false,
                                                        size,
                                                        modified_unix,
                                                        None,
                                                        q,
                                                        now,
                                                    ) {
                                                        let pat_ok = if let Some(ref re) = q.regex_pat {
                                                            if !re.is_match(&name) {
                                                                false
                                                            } else if fast_needle.is_some() || text_tokens.is_empty() {
                                                                true
                                                            } else {
                                                                matches_name_tokens(
                                                                    &name.to_ascii_lowercase(),
                                                                    text_tokens,
                                                                )
                                                            }
                                                        } else if fast_needle.is_some()
                                                            || text_tokens.is_empty()
                                                        {
                                                            true
                                                        } else {
                                                            matches_name_tokens(
                                                                &name.to_ascii_lowercase(),
                                                                text_tokens,
                                                            )
                                                        };
                                                        if pat_ok {
                                                            let cloud_state =
                                                                super::CloudSyncState::from_attrs(attrs);
                                                            let full_path =
                                                                PathBuf::from(&item.dir).join(&name);
                                                            let content_ok = match needle_lower {
                                                                Some(needle) => {
                                                                    cloud_state
                                                                        != super::CloudSyncState::OnlineOnly
                                                                        && contains_text_in_file(
                                                                            &full_path,
                                                                            size,
                                                                            needle,
                                                                        )
                                                                }
                                                                None => true,
                                                            };
                                                            if content_ok {
                                                                let display_rel = if multi_root {
                                                                    full_path.to_string_lossy().to_string()
                                                                } else {
                                                                    full_path
                                                                        .strip_prefix(
                                                                            &valid_roots[item.root_idx],
                                                                        )
                                                                        .map(|p| {
                                                                            p.to_string_lossy().to_string()
                                                                        })
                                                                        .unwrap_or_else(|_| {
                                                                            full_path
                                                                                .to_string_lossy()
                                                                                .to_string()
                                                                        })
                                                                };
                                                                let kind = classify_ext_lower(&ext);
                                                                if sent_count.fetch_add(1, Ordering::Relaxed)
                                                                    < max_results
                                                                {
                                                                    if tx
                                                                        .send(super::FileEntry {
                                                                            name,
                                                                            path: full_path,
                                                                            display_rel,
                                                                            is_dir: false,
                                                                            is_hidden: false,
                                                                            is_reparse,
                                                                            size,
                                                                            modified_unix,
                                                                            modified_label:
                                                                                format_relative_time_with_day(
                                                                                    modified_unix,
                                                                                    now,
                                                                                    now_day,
                                                                                ),
                                                                            size_label: format_size(size),
                                                                            kind,
                                                                            ext,
                                                                            tag: None,
                                                                            cloud_state,
                                                                        })
                                                                        .is_err()
                                                                    {
                                                                        stop_now = true;
                                                                        break;
                                                                    }
                                                                } else {
                                                                    stop_now = true;
                                                                    break;
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    if FindNextFileW(handle, &mut data).is_err() {
                                        break;
                                    }
                                }
                                let _ = FindClose(handle);
                            }
                            if stop_now {
                                break;
                            }
                        }
                    } else {
                        batch.clear();
                    }
                    finish_work_batch(lock, cv, &mut new_dirs, stop_now);
                }
            });
        }
        drop(tx);

        while let Ok(entry) = rx.recv() {
            if current_gen.load(Ordering::Relaxed) != gen_id {
                stop_flag.store(true, Ordering::Relaxed);
                break;
            }
            results.push(entry);
            let new_count = results.len() - last_emit_len;
            if new_count >= 25 || last_emit.elapsed() >= Duration::from_millis(120) {
                on_batch(&results[last_emit_len..]);
                last_emit = Instant::now();
                last_emit_len = results.len();
            }
            if results.len() >= max_results {
                stop_flag.store(true, Ordering::Relaxed);
                break;
            }
        }
        drop(rx);
    });

    results
}

pub fn recursive_search_roots(
    roots: &[PathBuf],
    q: &SearchQuery,
    gen_id: u64,
    current_gen: &AtomicU64,
    max_results: usize,
    on_batch: impl FnMut(&[super::FileEntry]),
) -> Vec<super::FileEntry> {
    recursive_search_roots_scoped(roots, roots.len() > 1, q, gen_id, current_gen, max_results, on_batch)
}

pub fn recursive_search(
    root: &Path,
    q: &SearchQuery,
    gen_id: u64,
    current_gen: &AtomicU64,
    max_results: usize,
) -> Vec<super::FileEntry> {
    recursive_search_roots(&[root.to_path_buf()], q, gen_id, current_gen, max_results, |_| {})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_monodrive_syntax() {
        let q = parse_query("ext:rs,toml size:>10mb modified:7d kind:code tag:work main");
        assert_eq!(q.exts, vec!["rs", "toml"]);
        assert_eq!(q.size_filter, Some((SizeOp::Gt, 10 * 1024 * 1024)));
        assert_eq!(q.modified_within_secs, Some(7 * 86_400));
        assert_eq!(q.kinds, vec![FileKind::Code]);
        assert_eq!(q.tag_filter, Some(FileTag::Work));
        assert_eq!(q.text, "main");
    }

    #[test]
    fn parses_contains_and_scope() {
        let q = parse_query(r#"in:"C:\Projects\Velum" contains:"hello world" foo"#);
        assert_eq!(q.scope_dir, Some(PathBuf::from(r"C:\Projects\Velum")));
        assert_eq!(q.contains.as_deref(), Some("hello world"));
        assert_eq!(q.text, "foo");
    }

    #[test]
    fn search_roots_respects_scope_and_skips_os_dirs() {
        assert!(should_skip_search_dir(".git", false));
        assert!(!should_skip_search_dir("WinSxS", false));
        assert!(should_skip_search_dir("WinSxS", true));
        assert!(should_skip_search_dir("$Recycle.Bin", true));

        let base = std::env::temp_dir().join("velum_multi_search_test");
        let a = base.join("drive_a");
        let b = base.join("drive_b");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("needle_one.txt"), b"x").unwrap();
        std::fs::write(b.join("needle_two.txt"), b"y").unwrap();

        let q = parse_query("needle");
        let gen_id = AtomicU64::new(1);
        let folder_only = recursive_search_roots(&[a.clone()], &q, 1, &gen_id, 50, |_| {});
        assert_eq!(folder_only.len(), 1);
        assert_eq!(folder_only[0].name, "needle_one.txt");
        assert_eq!(folder_only[0].display_rel, "needle_one.txt");

        let both = recursive_search_roots(&[a.clone(), b.clone()], &q, 1, &gen_id, 50, |_| {});
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(both.len(), 2);
        assert!(both.iter().all(|e| e.display_rel.contains('\\')));

        let proj = std::env::temp_dir().join("velum_target_search_test");
        let rel = proj.join("target").join("release");
        let deps = rel.join("deps");
        let _ = std::fs::remove_dir_all(&proj);
        std::fs::create_dir_all(&deps).unwrap();
        std::fs::write(rel.join("deadstream.exe"), b"bin").unwrap();
        std::fs::write(deps.join("deadstream.rlib"), b"lib").unwrap();
        let tq = parse_query("deadstream");
        let target_hits = recursive_search_roots(&[proj.clone()], &tq, 1, &gen_id, 50, |_| {});
        let _ = std::fs::remove_dir_all(&proj);
        assert_eq!(target_hits.len(), 1);
        assert_eq!(target_hits[0].name, "deadstream.exe");
    }

    #[test]
    fn pc_search_index_queries_and_filters_scopes() {
        let base = std::env::temp_dir().join("velum_pc_index_test");
        let a = base.join("alpha");
        let b = base.join("beta");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("Report_Final.pdf"), b"pdf").unwrap();
        std::fs::write(b.join("Report_Draft.txt"), b"txt").unwrap();

        let items = vec![
            (0u32, "Report_Final.pdf", 3u64),
            (1u32, "Report_Draft.txt", 3u64),
        ];
        let mut names = Vec::new();
        let mut lower_names = Vec::new();
        let mut idx_items = Vec::new();
        for (dir_idx, name, size) in items {
            let off = names.len() as u32;
            let len = name.len() as u16;
            let ext_len = name.rsplit_once('.').map(|(_, e)| e.len() as u16).unwrap_or(0);
            names.extend_from_slice(name.as_bytes());
            lower_names.extend(name.bytes().map(|c| c.to_ascii_lowercase()));
            idx_items.push(IndexEntry {
                dir_idx,
                name_off: off,
                name_len: len,
                ext_len,
                size,
                modified_unix: now_unix_secs(),
                attrs: 0x20,
            });
        }
        let dirs = vec![
            a.to_string_lossy().into_owned(),
            b.to_string_lossy().into_owned(),
        ];
        let dirs_lower = dirs.iter().map(|s| s.to_ascii_lowercase()).collect();
        let idx = PcSearchIndex {
            dirs,
            dirs_lower,
            names,
            lower_names,
            items: idx_items,
            dead_entries: HashSet::new(),
            complete: true,
            built_at: std::time::Instant::now(),
        };

        let gen_id = AtomicU64::new(1);
        let q = parse_query("report");
        let all_hits = idx.query(&[a.clone(), b.clone()], true, &q, 50, 1, &gen_id);
        assert_eq!(all_hits.len(), 2);

        let scoped_hits = idx.query(&[a.clone()], false, &q, 50, 1, &gen_id);
        assert_eq!(scoped_hits.len(), 1);
        assert_eq!(scoped_hits[0].name, "Report_Final.pdf");

        let q_pdf = parse_query("ext:pdf report final");
        let pdf_hits = idx.query(&[a, b], true, &q_pdf, 50, 1, &gen_id);
        assert_eq!(pdf_hits.len(), 1);
        assert_eq!(pdf_hits[0].ext, "pdf");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn explorer_wildcards_filters_and_exact_ranking_work() {
        let q = parse_query("type:folder datemodified:today filename:dead*");
        assert_eq!(q.kinds, vec![FileKind::Folder]);
        assert_eq!(q.modified_within_secs, Some(86_400));
        assert_eq!(q.text, "dead*");

        let mut names = Vec::new();
        let mut lower_names = Vec::new();
        let mut idx_items = Vec::new();
        let now = now_unix_secs();
        let mut push_item = |name: &str| {
            let off = names.len() as u32;
            let len = name.len() as u16;
            let ext_len = name.rsplit_once('.').map(|(_, e)| e.len() as u16).unwrap_or(0);
            names.extend_from_slice(name.as_bytes());
            lower_names.extend(name.bytes().map(|c| c.to_ascii_lowercase()));
            idx_items.push(IndexEntry {
                dir_idx: 0,
                name_off: off,
                name_len: len,
                ext_len,
                size: 1024,
                modified_unix: now,
                attrs: 0x20,
            });
        };

        for i in 0..120 {
            push_item(&format!("my_deadstream_{i}.log"));
        }
        push_item("deadstream.exe.bak");
        push_item("deadstream.exe");

        let dirs = vec!["C:\\Projects\\DeadStream\\target\\release".to_string()];
        let dirs_lower = vec!["c:\\projects\\deadstream\\target\\release".to_string()];
        let idx = PcSearchIndex {
            dirs,
            dirs_lower,
            names,
            lower_names,
            items: idx_items,
            dead_entries: HashSet::new(),
            complete: true,
            built_at: std::time::Instant::now(),
        };

        let gen_id = AtomicU64::new(1);
        let q_exact = parse_query("deadstream.exe");
        let hits = idx.query(&[], true, &q_exact, 2, 1, &gen_id);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].name, "deadstream.exe");
        assert_eq!(hits[1].name, "deadstream.exe.bak");

        let q_wild = parse_query("dead*.exe");
        let wild_hits = idx.query(&[], true, &q_wild, 10, 1, &gen_id);
        assert_eq!(wild_hits.len(), 1);
        assert_eq!(wild_hits[0].name, "deadstream.exe");
        assert!(is_pc_search_roots(&[PathBuf::from("C:\\")]));
        assert!(!is_pc_search_roots(&[PathBuf::from("C:\\Users")]));

        let seeded = vec![hits[0].clone()];
        let merged = merge_search_results(&seeded, &[], 50);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].name, "deadstream.exe");
    }

    #[test]
    fn benchmark_pc_index_query_speed() {
        let mut names = Vec::with_capacity(200_000 * 18);
        let mut lower_names = Vec::with_capacity(200_000 * 18);
        let mut idx_items = Vec::with_capacity(200_000);
        let now = now_unix_secs();
        for i in 0..200_000usize {
            let name = if i == 199_500 {
                "deadstream.exe".to_string()
            } else {
                format!("project_asset_module_{i:06}.dat")
            };
            let off = names.len() as u32;
            let len = name.len() as u16;
            let ext_len = name.rsplit_once('.').map(|(_, e)| e.len() as u16).unwrap_or(0);
            names.extend_from_slice(name.as_bytes());
            lower_names.extend(name.bytes().map(|c| c.to_ascii_lowercase()));
            idx_items.push(IndexEntry {
                dir_idx: (i % 100) as u32,
                name_off: off,
                name_len: len,
                ext_len,
                size: 4096,
                modified_unix: now,
                attrs: 0x20,
            });
        }
        let dirs: Vec<String> = (0..100).map(|i| format!("C:\\Bench\\Dir_{i}")).collect();
        let dirs_lower = dirs.iter().map(|s| s.to_ascii_lowercase()).collect();
        let idx = PcSearchIndex {
            dirs,
            dirs_lower,
            names,
            lower_names,
            items: idx_items,
            dead_entries: HashSet::new(),
            complete: true,
            built_at: std::time::Instant::now(),
        };

        let gen_id = AtomicU64::new(1);
        let q = parse_query("deadstream.exe");
        let t0 = std::time::Instant::now();
        let hits = idx.query(&[], true, &q, 400, 1, &gen_id);
        let elapsed_us = t0.elapsed().as_micros();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "deadstream.exe");
        eprintln!("BENCH_200K_INDEX_QUERY_US={elapsed_us}");
    }

    #[test]
    fn simple_regex_matches_anchors_groups_classes_and_safety() {
        let re = SimpleRegex::compile(r"^img_[0-9]{0}\d+\.(png|jpg)$").unwrap();
        assert!(re.is_match("img_123.png"));
        assert!(re.is_match("IMG_001.JPG"));
        assert!(!re.is_match("ximg_123.png"));
        assert!(!re.is_match("img_123.pngx"));
        assert!(!re.is_match("img_.png"));

        let alt = SimpleRegex::compile(r"(foo|bar)_test").unwrap();
        assert!(alt.is_match("my_foo_test.rs"));
        assert!(alt.is_match("BAR_TEST"));
        assert!(!alt.is_match("baz_test"));

        let neg = SimpleRegex::compile(r"^[^a-z]+$").unwrap();
        assert!(neg.is_match("123_!@#"));
        assert!(!neg.is_match("123a"));
        assert!(!neg.is_match("ABC"));

        let neg_digits = SimpleRegex::compile(r"^[^0-9]+$").unwrap();
        assert!(neg_digits.is_match("hello_world"));
        assert!(!neg_digits.is_match("hello1"));

        let short = SimpleRegex::compile(r"^\w+\s\S+\d$").unwrap();
        assert!(short.is_match("file_1 ok9"));
        assert!(!short.is_match("file_1 ok"));

        assert!(SimpleRegex::compile("[abc").is_err());
        assert!(SimpleRegex::compile("[]").is_err());
        assert!(SimpleRegex::compile("(abc").is_err());
        assert!(SimpleRegex::compile("abc)").is_err());
        assert!(SimpleRegex::compile("[z-a]").is_err());
        assert!(SimpleRegex::compile("a{999}").is_err());
        let deep = format!("{}a{}", "(".repeat(70), ")".repeat(70));
        assert!(SimpleRegex::compile(&deep).is_err());

        let evil = SimpleRegex::compile("(a+)+b").unwrap();
        assert!(!evil.is_match(&"a".repeat(60)));
        assert!(evil.is_match("aaaaab"));
    }

    #[test]
    fn search_query_regex_and_pc_index_deltas() {
        let q = parse_query(r"ext:png regex:^img_\d+\.png$");
        assert_eq!(q.exts, vec!["png"]);
        assert!(q.regex_pat.is_some());
        assert!(q.has_filters());
        assert!(!q.is_empty());
        assert!(matches_name("IMG_042.png", &q));
        assert!(!matches_name("thumb_042.png", &q));

        let q_force = parse_query_with_opts(r"^(foo|bar)_test$", true);
        assert!(q_force.regex_pat.is_some());
        assert!(matches_name("foo_test", &q_force));
        assert!(!matches_name("foo_test_extra", &q_force));

        let dir_a = PathBuf::from(r"C:\DeltaTest\Alpha");
        let dir_b = PathBuf::from(r"C:\DeltaTest\Beta");
        let now = now_unix_secs();
        let mut idx = PcSearchIndex {
            dirs: vec![dir_a.to_string_lossy().into_owned()],
            dirs_lower: vec![dir_a.to_string_lossy().to_ascii_lowercase()],
            names: b"old_file.txt".to_vec(),
            lower_names: b"old_file.txt".to_vec(),
            items: vec![IndexEntry {
                dir_idx: 0,
                name_off: 0,
                name_len: 12,
                ext_len: 3,
                size: 100,
                modified_unix: now,
                attrs: 0x20,
            }],
            dead_entries: HashSet::new(),
            complete: true,
            built_at: std::time::Instant::now(),
        };

        idx.insert_or_replace_dir_entries(
            &dir_a,
            &[
                ("img_007.png".to_string(), false, 2048, now),
                ("notes.md".to_string(), false, 512, now),
            ],
        );
        idx.insert_or_replace_dir_entries(
            &dir_b,
            &[("img_999.jpg".to_string(), false, 4096, now)],
        );

        let gen_id = AtomicU64::new(1);
        let old_hits = idx.query(&[], true, &parse_query("old_file"), 20, 1, &gen_id);
        assert!(old_hits.is_empty());

        let re_hits = idx.query(
            &[],
            true,
            &parse_query(r"regex:^img_\d+\.(png|jpg)$"),
            20,
            1,
            &gen_id,
        );
        assert_eq!(re_hits.len(), 2);

        idx.remove_paths(&[dir_b.join("img_999.jpg")]);
        let after_del = idx.query(
            &[],
            true,
            &parse_query(r"regex:^img_\d+\.(png|jpg)$"),
            20,
            1,
            &gen_id,
        );
        assert_eq!(after_del.len(), 1);
        assert_eq!(after_del[0].name, "img_007.png");

        assert!(PcSearchIndex::query_usn_journal_cursor('?').is_none());
        assert!(PcSearchIndex::read_usn_journal_deltas('?', 0, 0).is_none());
    }
}
