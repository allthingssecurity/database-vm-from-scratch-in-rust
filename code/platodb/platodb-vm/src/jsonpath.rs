//! The SQL/JSON path language (chapter 16, spec 11.11): the small
//! language inside `JSON_VALUE(doc, '$.links[*] ? (@.kind == "git")')`
//! that says which parts of a document a query wants. A path is read
//! left to right: `$` is the whole document, each step after it takes
//! the items the steps before it found and gives new ones.
//!
//! - `.name` (or `."any name"`): the member of that name of an object;
//! - `.*`: every member's value; `[*]`: every element of an array;
//! - `[0]`, `[last]`, `[1 to 3]`, `[0, last - 1]`: elements by position;
//! - `? (predicate)`: keeps the items for which the predicate is true.
//!   Inside it `@` is the item being tested; comparisons (`==`, `!=`,
//!   `<`, `<=`, `>`, `>=`), `&&`, `||`, `!` and `exists (path)`.
//!
//! Two modes. `lax` (the default) forgives a document whose shape is
//! not what the path expects: a member asked of an array is asked of
//! each element, a subscript of a non-array treats it as an array of one,
//! and a member that is missing gives nothing. `strict` makes those
//! errors. These are PostgreSQL's rules (`jsonpath_exec.c`), which follow
//! the standard; this is the subset platodb implements. It is not RFC
//! 9535's JSONPath, a different language with the same `$`.
//!
//! Evaluation reads the document's encoding in place and returns slices
//! of it, so nothing is copied or parsed but what the path touches.

use platodb_format::json::{self, Node};
use std::cmp::Ordering;
use std::fmt;

/// A parsed path.
#[derive(Debug, Clone, PartialEq)]
pub struct Path {
    pub strict: bool,
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Member(String),
    AnyMember,
    AnyElement,
    Elements(Vec<(Index, Option<Index>)>),
    Filter(Box<Pred>),
}

/// A position in an array: a number, or `last` minus a number.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Index {
    At(i64),
    Last(i64),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Pred {
    Cmp(CmpOp, Operand, Operand),
    And(Box<Pred>, Box<Pred>),
    Or(Box<Pred>, Box<Pred>),
    Not(Box<Pred>),
    Exists(Operand),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmpOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

/// One side of a comparison: a path from `@` or `$`, or a literal (kept
/// as its encoding, so that it compares the way document items do).
#[derive(Debug, Clone, PartialEq)]
pub enum Operand {
    Current(Vec<Step>),
    Root(Vec<Step>),
    Literal(Vec<u8>),
}

/// The most steps and the deepest predicate a path may have: a path is
/// text from a query, and the parser and evaluator recurse on it.
pub const MAX_PATH_DEPTH: usize = 32;
/// The longest path text, in bytes.
pub const MAX_PATH_LEN: usize = 4096;

/// A path error: SQLSTATE 42601 for a path that does not parse (it is
/// found when the statement compiles), 2203x for a strict-mode error
/// that only the document can cause.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathError {
    pub code: &'static str,
    pub msg: String,
}

fn perr(code: &'static str, msg: impl Into<String>) -> PathError {
    PathError {
        code,
        msg: msg.into(),
    }
}

impl Path {
    pub fn parse(text: &str) -> Result<Path, PathError> {
        if text.len() > MAX_PATH_LEN {
            return Err(perr(
                "42601",
                format!("a JSON path is at most {MAX_PATH_LEN} bytes"),
            ));
        }
        let mut p = Lexer {
            s: text.as_bytes(),
            pos: 0,
            depth: 0,
        };
        p.ws();
        let strict = if p.word("strict") {
            true
        } else {
            p.word("lax");
            false
        };
        p.ws();
        if !p.eat(b'$') {
            return Err(p.syntax("a JSON path starts with $"));
        }
        let steps = p.steps()?;
        p.ws();
        if p.pos != p.s.len() {
            return Err(p.syntax("unexpected text"));
        }
        Ok(Path { strict, steps })
    }

    /// The items the path selects from the document `doc` (an encoding,
    /// spec 3.3), as slices of it, in document order.
    pub fn eval<'a>(&self, doc: &'a [u8]) -> Result<Vec<&'a [u8]>, PathError> {
        let cx = Cx {
            strict: self.strict,
            root: doc,
        };
        cx.steps(&self.steps, vec![doc])
    }
}

/// What a path is evaluated in: its mode and the document's root.
struct Cx<'a> {
    strict: bool,
    root: &'a [u8],
}

fn node(b: &[u8]) -> Result<Node<'_>, PathError> {
    json::node(b).map_err(|e| perr("XX001", format!("json: {e}")))
}

impl<'a> Cx<'a> {
    fn steps(
        &self,
        steps: &[Step],
        mut items: Vec<&'a [u8]>,
    ) -> Result<Vec<&'a [u8]>, PathError> {
        for s in steps {
            let mut next = Vec::new();
            for it in items {
                self.step(s, it, &mut next, true)?;
            }
            items = next;
        }
        Ok(items)
    }

    /// One step applied to one item. `unwrap`: in lax mode an array met
    /// by a member, wildcard-member or filter step is opened and the
    /// step applied to its elements (one level only).
    fn step(
        &self,
        s: &Step,
        it: &'a [u8],
        out: &mut Vec<&'a [u8]>,
        unwrap: bool,
    ) -> Result<(), PathError> {
        let n = node(it)?;
        if let (Node::Array(a), false, true) = (n, self.strict, unwrap)
            && matches!(s, Step::Member(_) | Step::AnyMember | Step::Filter(_))
        {
            for i in 0..a.len() {
                let e = a.element(i).ok_or(perr("XX001", "json element"))?;
                self.step(s, e, out, false)?;
            }
            return Ok(());
        }
        match s {
            Step::Member(k) => match n {
                Node::Object(o) => match o.find(k) {
                    Some(v) => out.push(v),
                    None if self.strict => {
                        return Err(perr(
                            "2203A",
                            format!("JSON object does not contain key \"{k}\""),
                        ));
                    }
                    None => {}
                },
                _ if self.strict => {
                    return Err(perr(
                        "2203A",
                        "jsonpath member accessor can only be applied to \
                         an object",
                    ));
                }
                _ => {}
            },
            Step::AnyMember => match n {
                Node::Object(o) => {
                    for i in 0..o.len() {
                        let (_, v) =
                            o.entry(i).ok_or(perr("XX001", "json entry"))?;
                        out.push(v);
                    }
                }
                _ if self.strict => {
                    return Err(perr(
                        "2203C",
                        "jsonpath wildcard member accessor can only be \
                         applied to an object",
                    ));
                }
                _ => {}
            },
            Step::AnyElement => match n {
                Node::Array(a) => {
                    for i in 0..a.len() {
                        out.push(
                            a.element(i)
                                .ok_or(perr("XX001", "json element"))?,
                        );
                    }
                }
                _ if self.strict => {
                    return Err(perr(
                        "22039",
                        "jsonpath wildcard array accessor can only be \
                         applied to an array",
                    ));
                }
                // Lax: a lone value is an array of one.
                _ => out.push(it),
            },
            Step::Elements(list) => {
                // Lax: a lone value is an array of one.
                let arr = match n {
                    Node::Array(a) => Some(a),
                    _ if self.strict => {
                        return Err(perr(
                            "22039",
                            "jsonpath array accessor can only be applied \
                                 to an array",
                        ));
                    }
                    _ => None,
                };
                let len = arr.map_or(1, |a| a.len());
                let get = |i: usize| match arr {
                    Some(a) => a.element(i),
                    None => (i == 0).then_some(it),
                };
                for &(from, to) in list {
                    let lo = resolve(from, len);
                    let hi = to.map_or(lo, |t| resolve(t, len));
                    if self.strict
                        && (lo < 0
                            || hi < 0
                            || lo >= len as i64
                            || hi >= len as i64)
                    {
                        return Err(perr(
                            "22033",
                            "jsonpath array subscript is out of bounds",
                        ));
                    }
                    let (lo, hi) = (lo.max(0), hi.min(len as i64 - 1));
                    let mut i = lo;
                    while i <= hi {
                        if let Some(e) = get(i as usize) {
                            out.push(e);
                        }
                        i += 1;
                    }
                }
            }
            Step::Filter(p) => {
                if self.pred(p, it) == Some(true) {
                    out.push(it);
                }
            }
        }
        Ok(())
    }

    /// A predicate on the item `cur`: true, false, or unknown (None).
    /// Errors inside a predicate make it unknown, in both modes.
    fn pred(&self, p: &Pred, cur: &'a [u8]) -> Option<bool> {
        match p {
            Pred::And(a, b) => match (self.pred(a, cur), self.pred(b, cur)) {
                (Some(false), _) | (_, Some(false)) => Some(false),
                (Some(true), Some(true)) => Some(true),
                _ => None,
            },
            Pred::Or(a, b) => match (self.pred(a, cur), self.pred(b, cur)) {
                (Some(true), _) | (_, Some(true)) => Some(true),
                (Some(false), Some(false)) => Some(false),
                _ => None,
            },
            Pred::Not(a) => self.pred(a, cur).map(|b| !b),
            Pred::Exists(o) => match self.operand(o, cur) {
                Ok(items) => Some(!items.is_empty()),
                Err(_) => None,
            },
            Pred::Cmp(op, l, r) => {
                let (Ok(l), Ok(r)) =
                    (self.operand(l, cur), self.operand(r, cur))
                else {
                    return None;
                };
                // Every pair is compared (PostgreSQL's executePredicate):
                // lax stops at the first true, strict at the first
                // unknown.
                let (mut found, mut unknown) = (false, false);
                for x in &l {
                    for y in &r {
                        match compare(*op, x, y) {
                            None if self.strict => return None,
                            None => unknown = true,
                            Some(true) if !self.strict => return Some(true),
                            Some(true) => found = true,
                            Some(false) => {}
                        }
                    }
                }
                if found {
                    Some(true)
                } else if unknown {
                    None
                } else {
                    Some(false)
                }
            }
        }
    }

    /// The items of one side of a comparison. In lax mode an array that
    /// a path gives is opened into its elements.
    fn operand(
        &self,
        o: &Operand,
        cur: &'a [u8],
    ) -> Result<Vec<Lit<'a>>, PathError> {
        let items = match o {
            Operand::Literal(b) => return Ok(vec![Lit::Owned(b.clone())]),
            Operand::Current(steps) => self.steps(steps, vec![cur])?,
            Operand::Root(steps) => self.steps(steps, vec![self.root])?,
        };
        let mut out = Vec::new();
        for it in items {
            match node(it)? {
                Node::Array(a) if !self.strict => {
                    for i in 0..a.len() {
                        out.push(Lit::Slice(
                            a.element(i)
                                .ok_or(perr("XX001", "json element"))?,
                        ));
                    }
                }
                _ => out.push(Lit::Slice(it)),
            }
        }
        Ok(out)
    }
}

/// An item to compare: from the document, or a literal of the path.
enum Lit<'a> {
    Slice(&'a [u8]),
    Owned(Vec<u8>),
}

impl Lit<'_> {
    fn bytes(&self) -> &[u8] {
        match self {
            Lit::Slice(b) => b,
            Lit::Owned(b) => b,
        }
    }
}

fn resolve(i: Index, len: usize) -> i64 {
    match i {
        Index::At(n) => n,
        Index::Last(k) => len as i64 - 1 - k,
    }
}

/// Compares two items (PostgreSQL's `compareItems`): numbers by value,
/// strings by their bytes, booleans and nulls by equality only. A null
/// against a non-null is false (true for `!=`); any other pair of
/// different kinds, or an array or object, is unknown.
fn compare(op: CmpOp, a: &Lit<'_>, b: &Lit<'_>) -> Option<bool> {
    let (x, y) = (json::node(a.bytes()).ok()?, json::node(b.bytes()).ok()?);
    let ord = match (x, y) {
        (Node::Null, Node::Null) => Ordering::Equal,
        (Node::Null, _) | (_, Node::Null) => return Some(op == CmpOp::Ne),
        (Node::Bool(p), Node::Bool(q)) => {
            if !matches!(op, CmpOp::Eq | CmpOp::Ne) {
                return None;
            }
            p.cmp(&q)
        }
        (Node::Str(p), Node::Str(q)) => p.as_bytes().cmp(q.as_bytes()),
        (Node::Int(p), Node::Int(q)) => p.cmp(&q),
        (Node::Float(p), Node::Float(q)) => p.total_cmp(&q),
        (Node::Int(p), Node::Float(q)) => int_float(p, q),
        (Node::Float(p), Node::Int(q)) => int_float(q, p).reverse(),
        _ => return None,
    };
    Some(match op {
        CmpOp::Eq => ord == Ordering::Equal,
        CmpOp::Ne => ord != Ordering::Equal,
        CmpOp::Lt => ord == Ordering::Less,
        CmpOp::Le => ord != Ordering::Greater,
        CmpOp::Gt => ord == Ordering::Greater,
        CmpOp::Ge => ord != Ordering::Less,
    })
}

/// An int against a finite float, exactly: no rounding of the int to a
/// double, which would make 2^53 + 1 equal 2^53.
pub fn int_float(i: i64, f: f64) -> Ordering {
    const LIMIT: f64 = 9_223_372_036_854_775_808.0; // 2^63
    if f >= LIMIT {
        return Ordering::Less;
    }
    if f < -LIMIT {
        return Ordering::Greater;
    }
    let t = f.trunc();
    match i.cmp(&(t as i64)) {
        Ordering::Equal => 0.0f64.total_cmp(&(f - t)).then(Ordering::Equal),
        o => o,
    }
}

struct Lexer<'a> {
    s: &'a [u8],
    pos: usize,
    depth: usize,
}

impl Lexer<'_> {
    fn syntax(&self, what: &str) -> PathError {
        perr(
            "42601",
            format!(
                "syntax error in JSON path at position {}: {what}",
                self.pos
            ),
        )
    }

    fn ws(&mut self) {
        while self.s.get(self.pos).is_some_and(u8::is_ascii_whitespace) {
            self.pos += 1;
        }
    }

    fn eat(&mut self, c: u8) -> bool {
        self.ws();
        if self.s.get(self.pos) == Some(&c) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn eat2(&mut self, t: &[u8]) -> bool {
        self.ws();
        if self.s[self.pos..].starts_with(t) {
            self.pos += t.len();
            true
        } else {
            false
        }
    }

    /// A keyword, if it is the next word (not the start of a longer one).
    fn word(&mut self, w: &str) -> bool {
        self.ws();
        let end = self.pos + w.len();
        let follows = self.s.get(end).is_some_and(|c| ident_char(*c));
        if self.s[self.pos..].starts_with(w.as_bytes()) && !follows {
            self.pos = end;
            true
        } else {
            false
        }
    }

    fn deeper(&mut self) -> Result<(), PathError> {
        self.depth += 1;
        if self.depth > MAX_PATH_DEPTH {
            return Err(perr(
                "54001",
                format!("a JSON path nests at most {MAX_PATH_DEPTH} levels"),
            ));
        }
        Ok(())
    }

    fn steps(&mut self) -> Result<Vec<Step>, PathError> {
        let mut steps = Vec::new();
        loop {
            if steps.len() >= MAX_PATH_DEPTH {
                return Err(perr(
                    "54001",
                    format!("a JSON path has at most {MAX_PATH_DEPTH} steps"),
                ));
            }
            if self.eat(b'.') {
                if self.eat(b'*') {
                    steps.push(Step::AnyMember);
                } else if self.s.get(self.pos) == Some(&b'"') {
                    steps.push(Step::Member(self.string()?));
                } else {
                    let start = self.pos;
                    while self.s.get(self.pos).is_some_and(|c| ident_char(*c)) {
                        self.pos += 1;
                    }
                    if start == self.pos || self.s[start].is_ascii_digit() {
                        return Err(self.syntax("expected a member name"));
                    }
                    let k = std::str::from_utf8(&self.s[start..self.pos])
                        .map_err(|_| self.syntax("member name"))?;
                    steps.push(Step::Member(k.to_string()));
                }
            } else if self.eat(b'[') {
                if self.eat(b'*') {
                    if !self.eat(b']') {
                        return Err(self.syntax("expected ]"));
                    }
                    steps.push(Step::AnyElement);
                    continue;
                }
                let mut list = Vec::new();
                loop {
                    let from = self.index()?;
                    let to = if self.word("to") {
                        Some(self.index()?)
                    } else {
                        None
                    };
                    list.push((from, to));
                    if self.eat(b']') {
                        break;
                    }
                    if !self.eat(b',') {
                        return Err(self.syntax("expected , or ]"));
                    }
                }
                steps.push(Step::Elements(list));
            } else if self.eat(b'?') {
                if !self.eat(b'(') {
                    return Err(self.syntax("expected ( after ?"));
                }
                self.deeper()?;
                let p = self.or()?;
                self.depth -= 1;
                if !self.eat(b')') {
                    return Err(self.syntax("expected )"));
                }
                steps.push(Step::Filter(Box::new(p)));
            } else {
                return Ok(steps);
            }
        }
    }

    fn index(&mut self) -> Result<Index, PathError> {
        if self.word("last") {
            if self.eat(b'-') {
                return Ok(Index::Last(self.int()?));
            }
            return Ok(Index::Last(0));
        }
        Ok(Index::At(self.int()?))
    }

    fn int(&mut self) -> Result<i64, PathError> {
        self.ws();
        let start = self.pos;
        if self.s.get(self.pos) == Some(&b'-') {
            self.pos += 1;
        }
        while self.s.get(self.pos).is_some_and(u8::is_ascii_digit) {
            self.pos += 1;
        }
        std::str::from_utf8(&self.s[start..self.pos])
            .ok()
            .and_then(|t| t.parse::<i64>().ok())
            .ok_or_else(|| self.syntax("expected an array index"))
    }

    fn or(&mut self) -> Result<Pred, PathError> {
        let mut l = self.and()?;
        while self.eat2(b"||") {
            let r = self.and()?;
            l = Pred::Or(Box::new(l), Box::new(r));
        }
        Ok(l)
    }

    fn and(&mut self) -> Result<Pred, PathError> {
        let mut l = self.unary()?;
        while self.eat2(b"&&") {
            let r = self.unary()?;
            l = Pred::And(Box::new(l), Box::new(r));
        }
        Ok(l)
    }

    fn unary(&mut self) -> Result<Pred, PathError> {
        self.deeper()?;
        let p = if self.eat(b'!') {
            if !self.eat(b'(') {
                return Err(self.syntax("expected ( after !"));
            }
            let p = self.or()?;
            if !self.eat(b')') {
                return Err(self.syntax("expected )"));
            }
            Pred::Not(Box::new(p))
        } else if self.word("exists") {
            if !self.eat(b'(') {
                return Err(self.syntax("expected ( after exists"));
            }
            let o = self.operand()?;
            if matches!(o, Operand::Literal(_)) {
                return Err(self.syntax("exists takes a path"));
            }
            if !self.eat(b')') {
                return Err(self.syntax("expected )"));
            }
            Pred::Exists(o)
        } else if self.eat(b'(') {
            let p = self.or()?;
            if !self.eat(b')') {
                return Err(self.syntax("expected )"));
            }
            p
        } else {
            let l = self.operand()?;
            let op = if self.eat2(b"==") {
                CmpOp::Eq
            } else if self.eat2(b"!=") || self.eat2(b"<>") {
                CmpOp::Ne
            } else if self.eat2(b"<=") {
                CmpOp::Le
            } else if self.eat2(b">=") {
                CmpOp::Ge
            } else if self.eat(b'<') {
                CmpOp::Lt
            } else if self.eat(b'>') {
                CmpOp::Gt
            } else {
                return Err(self.syntax("expected a comparison"));
            };
            let r = self.operand()?;
            Pred::Cmp(op, l, r)
        };
        self.depth -= 1;
        Ok(p)
    }

    fn operand(&mut self) -> Result<Operand, PathError> {
        self.ws();
        match self.s.get(self.pos) {
            Some(b'@') => {
                self.pos += 1;
                Ok(Operand::Current(self.steps()?))
            }
            Some(b'$') => {
                self.pos += 1;
                Ok(Operand::Root(self.steps()?))
            }
            Some(b'"') => {
                let s = self.string()?;
                Ok(Operand::Literal(json::encode(&json::Json::Str(s))))
            }
            _ => {
                // A JSON scalar: a number, true, false or null, read by
                // the document parser so that it compares the same way.
                let start = self.pos;
                while self.s.get(self.pos).is_some_and(|c| {
                    c.is_ascii_alphanumeric() || matches!(c, b'-' | b'+' | b'.')
                }) {
                    self.pos += 1;
                }
                let t = std::str::from_utf8(&self.s[start..self.pos])
                    .map_err(|_| self.syntax("literal"))?;
                match json::parse(t) {
                    Ok(b) if !t.is_empty() => Ok(Operand::Literal(b)),
                    _ => {
                        self.pos = start;
                        Err(self.syntax("expected @, $ or a literal"))
                    }
                }
            }
        }
    }

    /// A JSON string literal in double quotes, with JSON's escapes.
    fn string(&mut self) -> Result<String, PathError> {
        let start = self.pos;
        let mut i = self.pos + 1;
        while let Some(&c) = self.s.get(i) {
            if c == b'\\' {
                i += 2;
                continue;
            }
            if c == b'"' {
                break;
            }
            i += 1;
        }
        let text = self
            .s
            .get(start..=i)
            .and_then(|b| std::str::from_utf8(b).ok())
            .ok_or_else(|| self.syntax("unterminated string"))?;
        match json::parse_tree(text) {
            Ok(json::Json::Str(s)) => {
                self.pos = i + 1;
                Ok(s)
            }
            _ => Err(self.syntax("bad string")),
        }
    }
}

fn ident_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80
}

/// The canonical text of a path: what EXPLAIN shows and what an index
/// definition keeps, so that two spellings of one path match.
impl fmt::Display for Path {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.strict {
            write!(f, "strict ")?;
        }
        write!(f, "$")?;
        steps_text(f, &self.steps)
    }
}

fn steps_text(f: &mut fmt::Formatter<'_>, steps: &[Step]) -> fmt::Result {
    for s in steps {
        match s {
            Step::Member(k) => {
                let plain =
                    k.bytes().next().is_some_and(|c| !c.is_ascii_digit())
                        && k.bytes().all(ident_char)
                        && !matches!(k.as_str(), "last" | "to" | "exists");
                if plain {
                    write!(f, ".{k}")?;
                } else {
                    let mut q = String::new();
                    json::quote(&mut q, k);
                    write!(f, ".{q}")?;
                }
            }
            Step::AnyMember => write!(f, ".*")?,
            Step::AnyElement => write!(f, "[*]")?,
            Step::Elements(list) => {
                write!(f, "[")?;
                for (i, (a, b)) in list.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    index_text(f, *a)?;
                    if let Some(b) = b {
                        write!(f, " to ")?;
                        index_text(f, *b)?;
                    }
                }
                write!(f, "]")?;
            }
            Step::Filter(p) => write!(f, " ? ({})", PredText(p))?,
        }
    }
    Ok(())
}

fn index_text(f: &mut fmt::Formatter<'_>, i: Index) -> fmt::Result {
    match i {
        Index::At(n) => write!(f, "{n}"),
        Index::Last(0) => write!(f, "last"),
        Index::Last(k) => write!(f, "last - {k}"),
    }
}

struct PredText<'a>(&'a Pred);

impl fmt::Display for PredText<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let group = |f: &mut fmt::Formatter<'_>, p: &Pred| match p {
            Pred::And(..) | Pred::Or(..) => write!(f, "({})", PredText(p)),
            _ => write!(f, "{}", PredText(p)),
        };
        match self.0 {
            Pred::And(a, b) => {
                group(f, a)?;
                write!(f, " && ")?;
                group(f, b)
            }
            Pred::Or(a, b) => {
                group(f, a)?;
                write!(f, " || ")?;
                group(f, b)
            }
            Pred::Not(a) => write!(f, "!({})", PredText(a)),
            Pred::Exists(o) => write!(f, "exists ({})", OperandText(o)),
            Pred::Cmp(op, l, r) => {
                let s = match op {
                    CmpOp::Eq => "==",
                    CmpOp::Ne => "!=",
                    CmpOp::Lt => "<",
                    CmpOp::Le => "<=",
                    CmpOp::Gt => ">",
                    CmpOp::Ge => ">=",
                };
                write!(f, "{} {s} {}", OperandText(l), OperandText(r))
            }
        }
    }
}

struct OperandText<'a>(&'a Operand);

impl fmt::Display for OperandText<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Operand::Current(s) => {
                write!(f, "@")?;
                steps_text(f, s)
            }
            Operand::Root(s) => {
                write!(f, "$")?;
                steps_text(f, s)
            }
            Operand::Literal(b) => {
                write!(f, "{}", json::to_text(b).map_err(|_| fmt::Error)?)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(doc: &str, path: &str) -> Result<Vec<String>, PathError> {
        let d = json::parse(doc).unwrap();
        let p = Path::parse(path)?;
        Ok(p.eval(&d)?
            .into_iter()
            .map(|b| json::to_text(b).unwrap())
            .collect())
    }

    const DOC: &str = r#"{"name": "Kalo", "age": 31, "tags": ["rust", "go"],
        "links": [{"kind": "github", "url": "g/k"},
                  {"kind": "blog", "url": "b/k"}],
        "settings": {"theme": "dark"}}"#;

    #[test]
    fn members_elements_and_filters() {
        assert_eq!(items(DOC, "$.name").unwrap(), ["\"Kalo\""]);
        assert_eq!(
            items(DOC, "$.links[*].kind").unwrap(),
            ["\"github\"", "\"blog\""]
        );
        // Lax: a member of an array is asked of each element.
        assert_eq!(items(DOC, "$.links.url").unwrap(), ["\"g/k\"", "\"b/k\""]);
        assert_eq!(items(DOC, "$.links[last].url").unwrap(), ["\"b/k\""]);
        assert_eq!(
            items(DOC, r#"$.links ? (@.kind == "blog").url"#).unwrap(),
            ["\"b/k\""]
        );
        assert_eq!(items(DOC, r#"$ ? (@.tags == "go").age"#).unwrap(), ["31"]);
        assert_eq!(
            items(DOC, "$ ? (@.age > 30.5 && exists (@.settings)).name")
                .unwrap(),
            ["\"Kalo\""]
        );
        assert_eq!(items(DOC, "$.missing").unwrap(), Vec::<String>::new());
        assert_eq!(items(DOC, "$.age[0]").unwrap(), ["31"]);
    }

    #[test]
    fn strict_mode_errors() {
        let e = items(DOC, "strict $.missing").unwrap_err();
        assert_eq!(e.code, "2203A");
        assert_eq!(e.msg, "JSON object does not contain key \"missing\"");
        assert_eq!(items(DOC, "strict $.links[5]").unwrap_err().code, "22033");
        assert_eq!(items(DOC, "strict $.age[0]").unwrap_err().code, "22039");
        // In strict mode an array is not opened for a member.
        assert_eq!(items(DOC, "strict $.links.url").unwrap_err().code, "2203A");
        assert_eq!(items(DOC, "strict $.links[*].url").unwrap().len(), 2);
    }

    #[test]
    fn canonical_text() {
        for (a, b) in [
            ("  $.a.\"b c\"[*]", "$.a.\"b c\"[*]"),
            ("lax $.\"a\"", "$.a"),
            ("strict $[0 to last-1, 3]", "strict $[0 to last - 1, 3]"),
            (
                "$?(@.k==\"x\"||!(@.n<1))",
                "$ ? (@.k == \"x\" || !(@.n < 1))",
            ),
        ] {
            assert_eq!(Path::parse(a).unwrap().to_string(), b);
            let again = Path::parse(b).unwrap();
            assert_eq!(again.to_string(), b);
        }
        for bad in ["", "a", "$.", "$[", "$ ? (@.a)", "$.a junk", "$[1 to]"] {
            assert_eq!(Path::parse(bad).unwrap_err().code, "42601", "{bad}");
        }
    }

    #[test]
    fn ints_and_floats_compare_exactly() {
        assert_eq!(int_float(1 << 53, 9007199254740992.0), Ordering::Equal);
        assert_eq!(
            int_float((1 << 53) + 1, 9007199254740992.0),
            Ordering::Greater
        );
        assert_eq!(int_float(3, 3.5), Ordering::Less);
        assert_eq!(int_float(-3, -3.5), Ordering::Greater);
        assert_eq!(int_float(i64::MAX, 9.3e18), Ordering::Less);
    }
}
