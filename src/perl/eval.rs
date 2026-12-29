//! Sandboxed interpreter for the Perl expressions found in configuration files and rules.
//! It has no access to files, processes or program state.
//!
//! Supported: numbers, strings (`'' "" q qq qw`), all operators except file tests, `m// s/// tr///
//! qr//`, lists, slices, array and hash references, `my` variables, `if`/`unless`/`for`
//! modifiers, `if {} else {}`, `for my $x (...) {}`, pure builtins and the pure functions of `Circos::Utils`,
//! `Math::Round`, `Math::VecStat` and `List::Util`. Anything else is an `Err`.
use super::V;
use super::num::{looks_like_number, merge_sort, round, sprintf, sprintf_max, str_to_num};
use super::rx::{Rx, Spans, groups, next_pos, quotemeta, rx_for};
use crate::circos::{constants, utils};
use smol_str::SmolStr;
use std::cmp::Ordering;
use std::rc::Rc;

/// Evaluate a Perl expression in scalar context. `Err` holds a message (Perl's `$@`).
/// `rand` supplies the next pseudo-random number in [0,1).
pub(crate) fn eval(expr: &str, rand: &mut dyn FnMut() -> f64) -> Result<V, String> {
    let (body, slots) = parse(expr)?;
    let mut interp = Interp::new(slots, rand);
    let v = interp.block(&body)?;
    // Containers do not outlive the evaluation, except for a result without references.
    let nested = match &v {
        V::Arr(a) => a.borrow().iter().any(V::is_ref),
        V::Hash(h) => h.borrow().values().any(V::is_ref),
        _ => false,
    };
    if nested {
        return Err("a list of references cannot be the result".into());
    }
    interp.result = v.clone();
    Ok(v)
}
type R<T> = Result<T, String>;

/// Greatest height of the syntax tree; bounds the recursion of evaluation and drop.
const MAX_HEIGHT: u16 = 200;
/// Greatest nesting depth accepted by the parser.
const MAX_NEST: u16 = 60;
/// Work limit of one evaluation: about one unit per operation, quarter list element, 4 bytes
/// written or 64 bytes read. A unit takes at most about 0.2 µs and 25 bytes of memory.
const FUEL: usize = 1 << 23;
/// Greatest length of an expression.
const MAX_LEN: usize = 1 << 20;
/// Greatest number of `my` variables.
const MAX_VARS: usize = 1000;
/// Character that separates tokens like a space, and is ignored within quotes. The text of a
/// number is followed by it, so that `var(x).5` is not read as a decimal number.
pub(crate) const BREAK: char = '\u{2}';
const BREAK_BYTE: u8 = BREAK as u8;

// ---- syntax tree ---------------------------------------------------------------------------

struct E {
    k: K,
    h: u16,
}
type B = Box<E>;

enum K {
    Const(V),
    /// String made of the scalar values of the parts.
    Interp(Vec<E>),
    /// `"@x"`
    Joined(B),
    List(Vec<E>),
    /// `my $x`; also the container behind `my @x` and `my %x`.
    Slot(usize),
    /// Array or hash contents of a reference.
    Arr(B),
    Hash(B),
    Topic,
    SortA,
    SortB,
    /// `$&`, `$1`, ...
    Capture(usize),
    Index(B, B),
    Key(B, B),
    LastIndex(B),
    /// `(list)[indices]`
    Slice(B, B),
    /// `@h{keys}`
    HashSlice(B, B),
    /// `my` declaration: sigil and slot, or None for an `undef` placeholder.
    My(Vec<Option<(u8, usize)>>, bool),
    AnonArr(B),
    AnonHash(B),
    MakeRef(B),
    Not(B),
    Neg(B),
    BitNot(B),
    Bin(Op, B, B),
    /// `a < b < c`
    Chain(B, Vec<(Op, E)>),
    And(B, B),
    Or(B, B),
    Dor(B, B),
    Xor(B, B),
    /// Conditions with their values, and the value if none is true
    Cond(Vec<(E, E)>, B),
    Range(B, B),
    Assign(B, B),
    OpAssign(Op, B, B),
    /// pre/post, increment
    Inc(bool, f64, B),
    Match(Option<B>, B, bool, bool),
    Subst(Option<B>, B, B, bool, bool),
    Trans(Option<B>, Box<Tr>),
    Call(F, Vec<E>),
    NoSuchFn(SmolStr),
    /// `map`, `grep`; function and list
    Map(bool, B, B),
    Sort(Option<B>, B),
    Split(B, Vec<E>, bool),
    /// Variable (`$_` by default), list and body.
    For(Option<usize>, B, B),
    Block(Vec<E>),
}

struct Tr {
    /// Sorted if `complement`.
    from: Vec<char>,
    to: Vec<char>,
    complement: bool,
    delete: bool,
    squeeze: bool,
    ret: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Op {
    Pow,
    Mul,
    Div,
    Mod,
    Rep,
    Add,
    Sub,
    Cat,
    Shl,
    Shr,
    Lt,
    Gt,
    Le,
    Ge,
    SLt,
    SGt,
    SLe,
    SGe,
    Eq,
    Ne,
    Cmp,
    SEq,
    SNe,
    SCmp,
    BitAnd,
    BitOr,
    BitXor,
    AndAnd,
    OrOr,
    DorDor,
    Range,
    Quest,
    Assign,
    Comma,
    Bind,
    NBind,
    LAnd,
    LOr,
    LXor,
}

// Precedence levels, loosest first.
const LOW: u8 = 0;
const NOT: u8 = 2;
const COMMA: u8 = 4;
const ASSIGN: u8 = 5;
const COND: u8 = 6;
const RANGE: u8 = 7;
const OROR: u8 = 8;
const EQUALITY: u8 = 12;
const RELATIONAL: u8 = 13;
const SHIFT: u8 = 15;
const UNARY: u8 = 19;
const POW: u8 = 20;

impl Op {
    fn prec(self) -> u8 {
        use Op::*;
        match self {
            LOr | LXor => LOW,
            LAnd => 1,
            Comma => COMMA,
            Assign => ASSIGN,
            Quest => COND,
            Range => RANGE,
            OrOr | DorDor => OROR,
            AndAnd => 9,
            BitOr | BitXor => 10,
            BitAnd => 11,
            Eq | Ne | Cmp | SEq | SNe | SCmp => EQUALITY,
            Lt | Gt | Le | Ge | SLt | SGt | SLe | SGe => RELATIONAL,
            Shl | Shr => SHIFT,
            Add | Sub | Cat => 16,
            Mul | Div | Mod | Rep => 17,
            Bind | NBind => 18,
            Pow => POW,
        }
    }
}

const SYMBOLS: &[(&str, Op)] = &[
    ("<=>", Op::Cmp),
    ("...", Op::Range),
    ("**", Op::Pow),
    ("=~", Op::Bind),
    ("!~", Op::NBind),
    ("==", Op::Eq),
    ("!=", Op::Ne),
    ("<=", Op::Le),
    (">=", Op::Ge),
    ("&&", Op::AndAnd),
    ("||", Op::OrOr),
    ("//", Op::DorDor),
    ("..", Op::Range),
    ("<<", Op::Shl),
    (">>", Op::Shr),
    ("=>", Op::Comma),
    ("*", Op::Mul),
    ("/", Op::Div),
    ("%", Op::Mod),
    ("+", Op::Add),
    ("-", Op::Sub),
    (".", Op::Cat),
    ("<", Op::Lt),
    (">", Op::Gt),
    ("&", Op::BitAnd),
    ("|", Op::BitOr),
    ("^", Op::BitXor),
    ("?", Op::Quest),
    ("=", Op::Assign),
    (",", Op::Comma),
];

fn word_op(w: &str) -> Option<Op> {
    Some(match w {
        "x" => Op::Rep,
        "lt" => Op::SLt,
        "gt" => Op::SGt,
        "le" => Op::SLe,
        "ge" => Op::SGe,
        "eq" => Op::SEq,
        "ne" => Op::SNe,
        "cmp" => Op::SCmp,
        "and" => Op::LAnd,
        "or" => Op::LOr,
        "xor" => Op::LXor,
        _ => return None,
    })
}

macro_rules! functions {
    ($($v:ident $name:literal $kind:ident),* $(,)?) => {
        #[derive(Clone, Copy, PartialEq)]
        enum F { $($v),* }
        fn function(name: &str) -> Option<(F, Kind)> {
            Some(match name { $($name => (F::$v, Kind::$kind),)* _ => return None })
        }
    };
}
/// How a function takes its arguments.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// Named unary operator, `$_` by default.
    Topic,
    /// Named unary operator with an optional argument.
    Unary,
    /// List operator whose arguments are scalars.
    Scalars,
    /// List operator.
    List,
}
functions! {
    Abs "abs" Topic, Int "int" Topic, Sqrt "sqrt" Topic, Sin "sin" Topic, Cos "cos" Topic,
    Exp "exp" Topic, Log "log" Topic, Hex "hex" Topic, Oct "oct" Topic, Length "length" Topic,
    Uc "uc" Topic, Lc "lc" Topic, Ucfirst "ucfirst" Topic, Lcfirst "lcfirst" Topic,
    Ord "ord" Topic, Chr "chr" Topic, Quotemeta "quotemeta" Topic, Defined "defined" Topic,
    Ref "ref" Topic, Rand "rand" Unary, Scalar "scalar" Unary, Undef "undef" Unary,
    Keys "keys" Unary, Values "values" Unary, Exists "exists" Unary,
    Pop "pop" Unary, Shift "shift" Unary,
    Atan2 "atan2" Scalars, Substr "substr" Scalars, Index "index" Scalars,
    Rindex "rindex" Scalars,
    Push "push" List, Unshift "unshift" List, Join "join" List, Sprintf "sprintf" List,
    Reverse "reverse" List, Splice "splice" List,
    // imported by the packages in which upstream evaluates expressions
    Round "round" List, Nearest "nearest" List, Average "average" List, Sum "sum" List,
    Min "min" List, Max "max" List,
    AddThousands "add_thousands_separator" List, CompareStr "compare_str" List,
    DefinedAndZero "defined_and_zero" List, ExtractNumber "extract_number" List,
    FirstDefined "first_defined" List, IsBlank "is_blank" List, IsComment "is_comment" List,
    IsInList "is_in_list" List, IsInteger "is_integer" List, IsNumEqual "is_num_equal" List,
    IsNumNotequal "is_num_notequal" List, ListHasDefined "list_has_defined" List,
    Log10 "log10" List, Log2 "log2" List, MakeList "make_list" List,
    MatchString "match_string" List, NotDefinedOrOne "not_defined_or_one" List,
    PairwiseAnd "pairwise_and" List, PairwiseOr "pairwise_or" List,
    PutBetween "put_between" List, Remap "remap" List, RemapInt "remap_int" List,
    RemapRound "remap_round" List, RemapToList "remap_to_list" List, Replace "replace" List,
    RoundCustom "round_custom" List, RoundUp "round_up" List, SampleList "sample_list" List,
    SpanDistance "span_distance" List, StrToList "str_to_list" List,
    StripQuotes "strip_quotes" List, ToNumber "to_number" List, TrackR0 "track_r0" List,
    TrackR1 "track_r1" List,
}

/// Perl keywords and builtins that expressions may not use.
fn is_forbidden(w: &str) -> bool {
    matches!(
        w,
        "system"
            | "exec"
            | "open"
            | "eval"
            | "do"
            | "require"
            | "use"
            | "no"
            | "print"
            | "printf"
            | "say"
            | "die"
            | "warn"
            | "exit"
            | "fork"
            | "kill"
            | "unlink"
            | "rename"
            | "mkdir"
            | "rmdir"
            | "opendir"
            | "readdir"
            | "close"
            | "read"
            | "sysread"
            | "syswrite"
            | "readline"
            | "glob"
            | "chdir"
            | "chmod"
            | "chown"
            | "link"
            | "symlink"
            | "stat"
            | "lstat"
            | "sleep"
            | "alarm"
            | "wait"
            | "waitpid"
            | "sub"
            | "package"
            | "return"
            | "local"
            | "our"
            | "state"
            | "goto"
            | "last"
            | "next"
            | "redo"
            | "while"
            | "until"
            | "for"
            | "foreach"
            | "if"
            | "unless"
            | "else"
            | "elsif"
            | "bless"
            | "tie"
            | "select"
            | "socket"
            | "pack"
            | "unpack"
            | "time"
            | "times"
            | "localtime"
            | "gmtime"
            | "srand"
            | "delete"
            | "each"
            | "chomp"
            | "chop"
            | "pos"
            | "study"
            | "caller"
            | "wantarray"
            | "getppid"
            | "dump"
            | "umask"
            | "utime"
            | "truncate"
            | "binmode"
            | "eof"
            | "seek"
            | "tell"
            | "qx"
            | "lock"
            | "reset"
            | "vec"
            | "formline"
            | "carp"
            | "croak"
            | "confess"
            | "printinfo"
            | "printdumper"
    )
}

// ---- parser --------------------------------------------------------------------------------

struct Parser<'a> {
    src: &'a str,
    pos: usize,
    nest: u16,
    /// Variables in scope: sigil, name, slot, usable (a variable is not visible in the
    /// statement that declares it).
    vars: Vec<(u8, &'a str, usize, bool)>,
    slots: usize,
    /// First bareword seen; reported only if there is no syntax error, as in Perl.
    bareword: Option<&'a str>,
}

fn parse(src: &str) -> R<(Vec<E>, usize)> {
    if src.len() > MAX_LEN {
        return Err("expression is too long".into());
    }
    let mut p = Parser {
        src,
        pos: 0,
        nest: 0,
        vars: Vec::new(),
        slots: 0,
        bareword: None,
    };
    let body = p.statements(false)?;
    if let Some(w) = p.bareword {
        return Err(format!(
            "Bareword \"{w}\" not allowed while \"strict subs\" in use"
        ));
    }
    Ok((body, p.slots))
}

fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}
fn is_name_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_'
}

fn leaf(k: K) -> E {
    E { k, h: 1 }
}
fn constant(v: impl Into<V>) -> E {
    leaf(K::Const(v.into()))
}
fn un(k: fn(B) -> K, e: E) -> R<E> {
    let h = e.h;
    limit(h).map(|h| E {
        k: k(Box::new(e)),
        h,
    })
}
fn bin(k: impl FnOnce(B, B) -> K, a: E, b: E) -> R<E> {
    limit(a.h.max(b.h)).map(|h| E {
        k: k(Box::new(a), Box::new(b)),
        h,
    })
}
/// `a || b || c ...` for an associative operator, as a tree of small height. The order of evaluation
/// and the result do not depend on the shape of the tree.
fn balanced(k: fn(B, B) -> K, mut operands: Vec<E>) -> R<E> {
    while operands.len() > 1 {
        let mut half = Vec::with_capacity(operands.len().div_ceil(2));
        let mut it = operands.into_iter();
        while let Some(a) = it.next() {
            half.push(match it.next() {
                Some(b) => bin(k, a, b)?,
                None => a,
            });
        }
        operands = half;
    }
    operands.pop().ok_or_else(|| "missing operand".into())
}
fn conditional(branches: Vec<(E, E)>, other: E) -> R<E> {
    let h = branches.iter().map(|(c, v)| c.h.max(v.h)).max();
    let h = limit(h.unwrap_or(0).max(other.h))?;
    Ok(E {
        k: K::Cond(branches, Box::new(other)),
        h,
    })
}
fn limit(h: u16) -> R<u16> {
    if h >= MAX_HEIGHT {
        Err("expression is too complex".into())
    } else {
        Ok(h + 1)
    }
}
fn list(v: Vec<E>, k: impl FnOnce(Vec<E>) -> K) -> R<E> {
    limit(v.iter().map(|e| e.h).max().unwrap_or(0)).map(|h| E { k: k(v), h })
}

impl<'a> Parser<'a> {
    fn peek(&self) -> u8 {
        self.at(0)
    }
    fn at(&self, i: usize) -> u8 {
        self.src.as_bytes().get(self.pos + i).copied().unwrap_or(0)
    }
    fn rest(&self) -> &'a str {
        self.src.get(self.pos..).unwrap_or("")
    }
    fn eof(&self) -> bool {
        self.pos >= self.src.len()
    }
    /// Skip whitespace and comments.
    fn ws(&mut self) {
        loop {
            match self.peek() {
                b' ' | b'\t' | b'\n' | b'\r' | 0x0c | BREAK_BYTE => self.pos += 1,
                b'#' => self.pos += self.rest().find('\n').unwrap_or(self.rest().len()),
                _ => return,
            }
        }
    }
    fn eat(&mut self, c: u8) -> bool {
        self.ws();
        let hit = self.peek() == c && !self.eof();
        self.pos += usize::from(hit);
        hit
    }
    fn expect(&mut self, c: u8) -> R<()> {
        if self.eat(c) { Ok(()) } else { self.syntax() }
    }
    fn syntax<T>(&self) -> R<T> {
        let near: String = self.rest().chars().take(30).collect();
        Err(if near.is_empty() {
            "syntax error, at EOF".into()
        } else {
            format!("syntax error, near \"{near}\"")
        })
    }
    fn peek_word(&self) -> &'a str {
        let r = self.rest();
        if !is_name_start(self.peek()) {
            return "";
        }
        let n = r.bytes().take_while(|&c| is_word(c)).count();
        &r[..n]
    }
    fn enter(&mut self) -> R<()> {
        self.nest += 1;
        if self.nest > MAX_NEST {
            return Err("expression is nested too deeply".into());
        }
        Ok(())
    }

    // ---- statements ----

    /// Statements up to the end of input or, if `braced`, through the closing brace.
    fn statements(&mut self, braced: bool) -> R<Vec<E>> {
        self.enter()?;
        let scope = self.vars.len();
        self.introduce();
        let mut out = Vec::new();
        loop {
            while self.eat(b';') {}
            if braced && self.eat(b'}') {
                break;
            }
            if self.eof() {
                if braced {
                    return self.syntax();
                }
                break;
            }
            let w = self.peek_word();
            if matches!(w, "if" | "unless") {
                self.pos += w.len();
                out.push(self.if_statement(w == "unless")?);
                continue;
            }
            if matches!(w, "for" | "foreach") {
                self.pos += w.len();
                out.push(self.for_statement()?);
                continue;
            }
            let mut e = self.expr(LOW)?;
            self.ws();
            let w = self.peek_word();
            if matches!(w, "if" | "unless" | "for" | "foreach") {
                self.pos += w.len();
                let c = self.expr(LOW)?;
                e = match w {
                    "if" => bin(K::And, c, e)?,
                    "unless" => bin(K::Or, c, e)?,
                    _ => bin(|l, b| K::For(None, l, b), c, e)?,
                };
            }
            out.push(e);
            self.introduce();
            self.ws();
            if !(self.eof() || self.peek() == b';' || braced && self.peek() == b'}') {
                return self.syntax();
            }
        }
        self.vars.truncate(scope);
        self.nest -= 1;
        Ok(out)
    }
    /// Make the variables declared so far visible.
    fn introduce(&mut self) {
        for v in self.vars.iter_mut().rev() {
            if v.3 {
                break;
            }
            v.3 = true;
        }
    }
    fn block(&mut self) -> R<E> {
        self.expect(b'{')?;
        let b = self.statements(true)?;
        list(b, K::Block)
    }
    /// `for my $x (list) {...}`, `for $x (list) {...}` and `for (list) {...}`
    fn for_statement(&mut self) -> R<E> {
        self.ws();
        let scope = self.vars.len();
        let my = self.peek_word() == "my";
        if my {
            self.pos += 2;
        }
        let mut slot = None;
        if my || self.peek() == b'$' {
            if !self.eat(b'$') {
                return self.syntax();
            }
            let name = self.peek_word();
            self.pos += name.len();
            if my {
                slot = Some(self.new_var(b'$', name)?);
            } else if name != "_" {
                slot = self.lookup(b'$', name);
                if slot.is_none() {
                    return self.undeclared('$', name);
                }
            }
        }
        self.expect(b'(')?;
        let l = self.paren_list(b')')?;
        // the block makes the variable visible
        let body = self.block()?;
        self.vars.truncate(scope);
        bin(|l, b| K::For(slot, l, b), l, body)
    }
    fn new_var(&mut self, sigil: u8, name: &'a str) -> R<usize> {
        if name.is_empty() || name == "_" {
            return self.syntax();
        }
        if self.slots >= MAX_VARS {
            return Err("too many variables".into());
        }
        self.vars.push((sigil, name, self.slots, false));
        self.slots += 1;
        Ok(self.slots - 1)
    }
    fn if_statement(&mut self, negate: bool) -> R<E> {
        self.enter()?;
        let mut branches: Vec<(E, E)> = Vec::new();
        let r = loop {
            self.expect(b'(')?;
            let mut c = self.expr(LOW)?;
            self.expect(b')')?;
            if negate && branches.is_empty() {
                c = un(K::Not, c)?;
            }
            let then = self.block()?;
            self.ws();
            match self.peek_word() {
                "elsif" => {
                    self.pos += 5;
                    branches.push((c, then));
                }
                "else" => {
                    self.pos += 4;
                    branches.push((c, then));
                    let other = self.block()?;
                    break conditional(branches, other)?;
                }
                _ => {
                    let last = bin(K::And, c, then)?;
                    break if branches.is_empty() {
                        last
                    } else {
                        conditional(branches, last)?
                    };
                }
            }
        };
        self.nest -= 1;
        Ok(r)
    }

    // ---- operators ----

    /// Infix operator at the current position: operator, length, is it an `op=`.
    fn infix(&mut self) -> Option<(Op, usize, bool)> {
        self.ws();
        let c = self.peek();
        if is_name_start(c) {
            let w = self.peek_word();
            // `10x3`
            if c == b'x' && w.len() > 1 && w[1..].bytes().all(|c| c.is_ascii_digit()) {
                return Some((Op::Rep, 1, false));
            }
            if w == "x" && self.at(1) == b'=' && !matches!(self.at(2), b'=' | b'~' | b'>') {
                return Some((Op::Rep, 2, true));
            }
            return word_op(w).map(|o| (o, w.len(), false));
        }
        let r = self.rest();
        let &(s, op) = SYMBOLS.iter().find(|(s, _)| r.starts_with(s))?;
        use Op::*;
        let assignable = matches!(
            op,
            Pow | Mul
                | Div
                | Mod
                | Add
                | Sub
                | Cat
                | Shl
                | Shr
                | AndAnd
                | OrOr
                | DorDor
                | BitAnd
                | BitOr
                | BitXor
        );
        if assignable && self.at(s.len()) == b'=' && !matches!(self.at(s.len() + 1), b'=' | b'~') {
            return Some((op, s.len() + 1, true));
        }
        Some((op, s.len(), false))
    }

    /// Precedence climbing: everything binding at least as tightly as `min`.
    fn expr(&mut self, min: u8) -> R<E> {
        self.enter()?;
        self.ws();
        let mut left = if self.peek_word() == "not"
            && !self.autoquoted(3)
            && !self.rest()[3..].trim_start().starts_with('(')
        {
            self.pos += 3;
            un(K::Not, self.expr(NOT)?)?
        } else {
            self.unary()?
        };
        while let Some((op, len, assign)) = self.infix() {
            let prec = if assign { ASSIGN } else { op.prec() };
            if prec < min {
                break;
            }
            self.pos += len;
            left = self.infix_rest(left, op, prec, assign)?;
        }
        self.nest -= 1;
        Ok(left)
    }

    #[inline(never)]
    fn infix_rest(&mut self, left: E, op: Op, prec: u8, assign: bool) -> R<E> {
        if assign {
            let r = self.expr(ASSIGN)?;
            return bin(|a, b| K::OpAssign(op, a, b), left, r);
        }
        match op {
            Op::Comma => {
                let mut items = vec![left];
                while !self.list_end() {
                    items.push(self.expr(ASSIGN)?);
                    match self.infix() {
                        Some((Op::Comma, n, _)) => self.pos += n,
                        _ => break,
                    }
                }
                list(items, K::List)
            }
            Op::Assign => {
                let r = self.expr(ASSIGN)?;
                bin(K::Assign, left, r)
            }
            Op::Quest => {
                // `a ? b : c ? d : e`
                let mut cond = left;
                let mut branches = Vec::new();
                loop {
                    let value = self.expr(ASSIGN)?;
                    self.expect(b':')?;
                    branches.push((cond, value));
                    let rest = self.expr(COND + 1)?;
                    match self.infix() {
                        Some((Op::Quest, n, false)) => self.pos += n,
                        _ => return conditional(branches, rest),
                    }
                    cond = rest;
                }
            }
            Op::Range => {
                let r = self.expr(prec + 1)?;
                if matches!(self.infix(), Some((Op::Range, ..))) {
                    return self.syntax();
                }
                bin(K::Range, left, r)
            }
            Op::Pow => {
                let r = self.expr(POW)?;
                bin(|a, b| K::Bin(op, a, b), left, r)
            }
            Op::Bind | Op::NBind => {
                let r = self.expr(UNARY)?;
                self.bind(left, r, op == Op::NBind)
            }
            Op::Cmp | Op::SCmp => {
                let r = self.expr(prec + 1)?;
                if matches!(self.infix(), Some((o, ..)) if o.prec() == prec) {
                    return self.syntax();
                }
                bin(|a, b| K::Bin(op, a, b), left, r)
            }
            _ => {
                let r = self.expr(prec + 1)?;
                if matches!(prec, EQUALITY | RELATIONAL) {
                    let mut more = vec![(op, r)];
                    while let Some((o, n, false)) = self.infix() {
                        if o.prec() != prec {
                            break;
                        }
                        if matches!(o, Op::Cmp | Op::SCmp) {
                            return self.syntax();
                        }
                        self.pos += n;
                        more.push((o, self.expr(prec + 1)?));
                    }
                    if more.len() > 1 {
                        let h = more.iter().map(|m| m.1.h).max().unwrap_or(0).max(left.h);
                        return Ok(E {
                            h: limit(h)?,
                            k: K::Chain(Box::new(left), more),
                        });
                    }
                    return match more.pop() {
                        Some((op, r)) => bin(|a, b| K::Bin(op, a, b), left, r),
                        None => Ok(left),
                    };
                }
                let k = match op {
                    Op::AndAnd | Op::LAnd => Some(K::And as fn(B, B) -> K),
                    Op::OrOr | Op::LOr => Some(K::Or as fn(B, B) -> K),
                    Op::DorDor => Some(K::Dor as fn(B, B) -> K),
                    Op::Cat => Some((|a, b| K::Bin(Op::Cat, a, b)) as fn(B, B) -> K),
                    _ => None,
                };
                if let Some(k) = k {
                    let mut operands = vec![left, r];
                    while let Some((o, n, false)) = self.infix() {
                        if o != op {
                            break;
                        }
                        self.pos += n;
                        operands.push(self.expr(prec + 1)?);
                    }
                    return balanced(k, operands);
                }
                match op {
                    Op::LXor => bin(K::Xor, left, r),
                    _ => bin(|a, b| K::Bin(op, a, b), left, r),
                }
            }
        }
    }

    fn bind(&self, left: E, mut r: E, neg: bool) -> R<E> {
        let h = limit(left.h.max(r.h))?;
        let l = Some(Box::new(left));
        match &mut r.k {
            K::Match(t @ None, _, _, n) => {
                *t = l;
                *n = neg;
            }
            K::Subst(t @ None, ..) | K::Trans(t @ None, _) if !neg => *t = l,
            _ => {
                return Ok(E {
                    k: K::Match(l, Box::new(r), false, neg),
                    h,
                });
            }
        }
        Ok(E { k: r.k, h })
    }

    /// Is the next token one that cannot start another list element?
    fn list_end(&mut self) -> bool {
        self.ws();
        self.eof()
            || matches!(self.peek(), b')' | b']' | b'}' | b';' | b':')
            || matches!(
                self.peek_word(),
                "or" | "and" | "xor" | "if" | "unless" | "for" | "foreach"
            )
    }
    /// Can a term start here? Decides whether an operator without parentheses has arguments.
    fn term_follows(&mut self, list_op: bool) -> bool {
        if self.list_end() || word_op(self.peek_word()).is_some() {
            return false;
        }
        match self.peek() {
            b',' | b'?' | b'=' | b'*' | b'>' | b'|' | b'^' => false,
            b'/' | b'<' => list_op,
            b'%' => is_name_start(self.at(1)) || self.at(1) == b'$',
            b'&' => false,
            b'!' => !matches!(self.at(1), b'=' | b'~'),
            b'.' => self.at(1).is_ascii_digit(),
            _ => true,
        }
    }
    /// Is the word of `len` bytes here followed by `=>`?
    fn autoquoted(&self, len: usize) -> bool {
        self.src
            .get(self.pos + len..)
            .is_some_and(|r| r.trim_start().starts_with("=>"))
    }

    // ---- terms ----

    fn unary(&mut self) -> R<E> {
        self.ws();
        let c = self.peek();
        match c {
            b'!' => {
                self.pos += 1;
                un(K::Not, self.expr(UNARY)?)
            }
            b'~' => {
                self.pos += 1;
                un(K::BitNot, self.expr(UNARY)?)
            }
            b'\\' => {
                self.pos += 1;
                un(K::MakeRef, self.expr(UNARY)?)
            }
            b'+' | b'-' if self.at(1) == c => {
                self.pos += 2;
                let e = self.expr(POW + 1)?;
                let d = if c == b'+' { 1.0 } else { -1.0 };
                un(
                    if d > 0.0 {
                        |e| K::Inc(true, 1.0, e)
                    } else {
                        |e| K::Inc(true, -1.0, e)
                    },
                    e,
                )
            }
            b'+' => {
                self.pos += 1;
                self.expr(POW)
            }
            b'-' => {
                self.pos += 1;
                let w = self.peek_word();
                if !w.is_empty() {
                    if self.autoquoted(w.len())
                        || w.len() > 1
                            && function(w).is_none()
                            && !is_forbidden(w)
                            && !matches!(
                                w,
                                "qw" | "qq"
                                    | "tr"
                                    | "qr"
                                    | "my"
                                    | "map"
                                    | "grep"
                                    | "sort"
                                    | "split"
                            )
                            && self.at(w.len()) != b'('
                    {
                        self.pos += w.len();
                        return Ok(constant(format!("-{w}")));
                    }
                    if w.len() == 1 {
                        return Err(format!("file test -{w} is not allowed"));
                    }
                }
                let e = self.expr(POW)?;
                if let K::Const(V::Num(n)) = e.k {
                    return Ok(constant(-n));
                }
                un(K::Neg, e)
            }
            _ => {
                let e = self.postfix()?;
                self.ws();
                match self.rest().as_bytes() {
                    [b'+', b'+', ..] => {
                        self.pos += 2;
                        un(|e| K::Inc(false, 1.0, e), e)
                    }
                    [b'-', b'-', ..] => {
                        self.pos += 2;
                        un(|e| K::Inc(false, -1.0, e), e)
                    }
                    _ => Ok(e),
                }
            }
        }
    }

    fn postfix(&mut self) -> R<E> {
        let (mut e, mut subscripted) = self.primary()?;
        loop {
            self.ws();
            if self.rest().starts_with("->") {
                self.pos += 2;
                self.ws();
                if !matches!(self.peek(), b'[' | b'{') {
                    return Err("method calls are not allowed".into());
                }
            } else if !(subscripted && matches!(self.peek(), b'[' | b'{')) {
                return Ok(e);
            }
            e = self.subscript(e)?;
            subscripted = true;
        }
    }
    /// `[index]` or `{key}` applied to a reference.
    fn subscript(&mut self, container: E) -> R<E> {
        if self.eat(b'[') {
            let i = self.expr(LOW)?;
            self.expect(b']')?;
            bin(K::Index, container, i)
        } else {
            let k = self.hash_key()?;
            bin(K::Key, container, k)
        }
    }
    fn hash_key(&mut self) -> R<E> {
        self.expect(b'{')?;
        self.ws();
        let w = self.peek_word();
        if !w.is_empty() && self.src[self.pos + w.len()..].trim_start().starts_with('}') {
            self.pos += w.len();
            self.expect(b'}')?;
            return Ok(constant(w));
        }
        let k = self.expr(LOW)?;
        self.expect(b'}')?;
        Ok(k)
    }

    /// A term, and whether a directly following `[`/`{` subscripts it.
    fn primary(&mut self) -> R<(E, bool)> {
        self.ws();
        let c = self.peek();
        let plain = |e: E| Ok((e, false));
        match c {
            _ if self.eof() => self.syntax(),
            b'0'..=b'9' => plain(self.number()?),
            b'.' if self.at(1).is_ascii_digit() => plain(self.number()?),
            b'\'' => {
                let s = self.delimited()?;
                plain(constant(single_quoted(s, '\'')))
            }
            b'"' => {
                let s = self.delimited()?;
                plain(self.interpolate(s, false)?)
            }
            b'/' => {
                let s = self.delimited()?;
                plain(self.match_op(s, true)?)
            }
            b'(' => {
                self.pos += 1;
                let e = self.paren_list(b')')?;
                Ok((self.list_slice(e)?, false))
            }
            b'[' => {
                self.pos += 1;
                let e = self.paren_list(b']')?;
                plain(un(K::AnonArr, e)?)
            }
            b'{' => {
                self.pos += 1;
                let e = self.paren_list(b'}')?;
                plain(un(K::AnonHash, e)?)
            }
            b'$' | b'@' | b'%' => self.variable(),
            b'`' => Err("backticks are not allowed".into()),
            b'<' => Err("file input is not allowed".into()),
            _ if is_name_start(c) => self.word(),
            _ => self.syntax(),
        }
    }
    fn list_slice(&mut self, e: E) -> R<E> {
        if self.eat(b'[') {
            let i = self.paren_list(b']')?;
            return bin(K::Slice, e, i);
        }
        Ok(e)
    }
    /// `@`, `@[...]` or `@{...}` of a reference.
    fn slice(&mut self, e: E) -> R<E> {
        match self.peek() {
            b'[' => {
                let a = un(K::Arr, e)?;
                self.list_slice(a)
            }
            b'{' => {
                let k = self.hash_key()?;
                bin(K::HashSlice, e, k)
            }
            _ => un(K::Arr, e),
        }
    }
    /// List up to and including `close`. Always a `K::List`.
    fn paren_list(&mut self, close: u8) -> R<E> {
        if self.eat(close) {
            return Ok(leaf(K::List(Vec::new())));
        }
        let e = self.expr(LOW)?;
        self.expect(close)?;
        match e.k {
            K::List(_) => Ok(e),
            _ => list(vec![e], K::List),
        }
    }

    #[inline(never)]
    fn number(&mut self) -> R<E> {
        let r = self.rest();
        let b = r.as_bytes();
        let radix = |p: &str, base: u32| -> R<Option<(E, usize)>> {
            if !r.get(..p.len()).is_some_and(|x| x.eq_ignore_ascii_case(p)) {
                return Ok(None);
            }
            let body = &r[p.len()..];
            let n = body
                .bytes()
                .take_while(|&c| c == b'_' || (c as char).is_digit(base.max(10)))
                .count();
            let mut v = 0f64;
            for c in body[..n].chars().filter(|&c| c != '_') {
                match c.to_digit(base) {
                    Some(d) => v = v * f64::from(base) + f64::from(d),
                    None if base == 8 => return Err(format!("Illegal octal digit '{c}'")),
                    None => return Err(format!("Illegal binary digit '{c}'")),
                }
            }
            Ok(Some((constant(v), p.len() + n)))
        };
        for (p, base) in [("0x", 16), ("0b", 2)] {
            if let Some((e, n)) = radix(p, base)? {
                self.pos += n;
                return Ok(e);
            }
        }
        if b[0] == b'0'
            && b.get(1).is_some_and(|&c| c.is_ascii_digit() || c == b'_')
            && let Some((e, n)) = radix("0", 8)?
        {
            self.pos += n;
            return Ok(e);
        }
        let digits = |mut i: usize| {
            while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'_') {
                i += 1;
            }
            i
        };
        let mut i = digits(0);
        if b.get(i) == Some(&b'.') && b.get(i + 1) != Some(&b'.') {
            i = digits(i + 1);
            // `1.2.3` is a v-string in Perl; the text itself is more useful than control codes.
            if b[0] != b'.'
                && b.get(i) == Some(&b'.')
                && b.get(i + 1).is_some_and(u8::is_ascii_digit)
            {
                while b.get(i) == Some(&b'.') && b.get(i + 1).is_some_and(u8::is_ascii_digit) {
                    i = digits(i + 1);
                }
                self.pos += i;
                return Ok(constant(&r[..i]));
            }
        }
        if matches!(b.get(i), Some(b'e' | b'E')) {
            let j = i + 1 + usize::from(matches!(b.get(i + 1), Some(b'+' | b'-')));
            if b.get(j).is_some_and(u8::is_ascii_digit) {
                i = digits(j);
            }
        }
        self.pos += i;
        let t = &r[..i];
        Ok(constant(if t.contains('_') {
            str_to_num(&t.replace('_', ""))
        } else {
            str_to_num(t)
        }))
    }

    /// Text between the delimiter at the current position and its partner.
    fn delimited(&mut self) -> R<&'a str> {
        let r = self.rest();
        let mut it = r.char_indices();
        let Some((_, open)) = it.next() else {
            return self.syntax();
        };
        let close = closing(open);
        let mut depth = 0usize;
        while let Some((i, c)) = it.next() {
            if c == '\\' {
                it.next();
            } else if c == close {
                if depth == 0 {
                    self.pos += i + close.len_utf8();
                    return Ok(&r[open.len_utf8()..i]);
                }
                depth -= 1;
            } else if c == open {
                depth += 1;
            }
        }
        Err(format!(
            "Can't find string terminator {close:?} anywhere before EOF"
        ))
    }

    /// Parse `body` (a slice of the source) as a sub-expression.
    fn nested<T>(&mut self, body: &'a str, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        let (src, pos) = (self.src, self.pos);
        self.src = body;
        self.pos = 0;
        let r = f(self);
        self.src = src;
        self.pos = pos;
        r
    }

    fn match_op(&mut self, body: &'a str, interpolate: bool) -> R<E> {
        let flags = self.flags();
        let pat = self.pattern(body, interpolate, flags)?;
        let g = flags.contains('g');
        un(
            if g {
                |p| K::Match(None, p, true, false)
            } else {
                |p| K::Match(None, p, false, false)
            },
            pat,
        )
    }
    fn flags(&mut self) -> &'a str {
        let r = self.rest();
        let n = r.bytes().take_while(u8::is_ascii_alphabetic).count();
        // `/x/ and`, but `/x/and` is accepted by Perl too.
        let n = if word_op(&r[..n]).is_some_and(|o| !matches!(o, Op::Rep | Op::SGe)) {
            0
        } else {
            n
        };
        self.pos += n;
        &r[..n]
    }
    fn pattern(&mut self, body: &'a str, interpolate: bool, flags: &str) -> R<E> {
        if let Some(c) = flags.chars().find(|c| !"gimsxoeradulcn".contains(*c)) {
            return Err(format!("Unknown regexp modifier \"/{c}\""));
        }
        let e = if interpolate {
            self.interpolate(body, true)?
        } else {
            constant(body.replace(BREAK, ""))
        };
        let f: String = flags.chars().filter(|c| "imsx".contains(*c)).collect();
        if f.is_empty() {
            return Ok(e);
        }
        let pre = format!("(?{f})");
        if let K::Const(v) = &e.k {
            return Ok(constant(format!("{pre}{}", v.str())));
        }
        list(vec![constant(pre), e], K::Interp)
    }

    #[inline(never)]
    fn quote_op(&mut self, w: &'a str) -> R<Option<E>> {
        let start = self.pos;
        self.pos += w.len();
        if self.peek().is_ascii_whitespace() {
            self.ws();
        }
        let d = self.peek();
        if self.eof()
            || is_word(d)
            || matches!(d, b',' | b';' | b')')
            || d == b'=' && self.at(1) == b'>'
        {
            self.pos = start;
            return Ok(None);
        }
        let open = self.rest().chars().next().unwrap_or('/');
        let body = self.delimited()?;
        let close = closing(open);
        Ok(Some(match w {
            "q" => constant(single_quoted(body, close)),
            "qq" => self.interpolate(body, false)?,
            "qw" => {
                let e = list(
                    body.replace(BREAK, "")
                        .split_whitespace()
                        .map(constant)
                        .collect(),
                    K::List,
                )?;
                self.list_slice(e)?
            }
            "m" => self.match_op(body, open != '\'')?,
            "qr" => {
                let flags = self.flags();
                let e = self.pattern(body, open != '\'', "")?;
                let f: String = flags.chars().filter(|c| "imsx".contains(*c)).collect();
                let off = if f.contains('i') { "" } else { "-i" };
                list(
                    vec![constant(format!("(?{f}{off}:")), e, constant(")")],
                    K::Interp,
                )?
            }
            _ => {
                let second = if close == open {
                    self.pos -= close.len_utf8();
                    self.delimited()?
                } else {
                    self.ws();
                    self.delimited()?
                };
                let flags = self.flags();
                if w == "s" {
                    let pat = self.pattern(body, open != '\'', flags)?;
                    let rep = if flags.contains('e') {
                        self.nested(second, |p| p.statements(false))
                            .and_then(|b| list(b, K::Block))?
                    } else if open == '\'' {
                        constant(second)
                    } else {
                        self.interpolate(second, false)?
                    };
                    let (g, r) = (flags.contains('g'), flags.contains('r'));
                    bin(|p, s| K::Subst(None, p, s, g, r), pat, rep)?
                } else {
                    if let Some(c) = flags.chars().find(|c| !"cdsr".contains(*c)) {
                        return Err(format!("syntax error, unknown tr modifier {c:?}"));
                    }
                    let complement = flags.contains('c');
                    let mut from = tr_chars(body)?;
                    if complement {
                        from.sort_unstable();
                        from.dedup();
                    }
                    leaf(K::Trans(
                        None,
                        Box::new(Tr {
                            from,
                            complement,
                            to: tr_chars(second)?,
                            delete: flags.contains('d'),
                            squeeze: flags.contains('s'),
                            ret: flags.contains('r'),
                        }),
                    ))
                }
            }
        }))
    }

    /// A double-quoted string or regular expression body.
    fn interpolate(&mut self, body: &'a str, regex: bool) -> R<E> {
        if !body.contains(['$', '@', '\\', BREAK])
            || regex && !body.contains(['$', '@', BREAK]) && !body.contains("\\Q")
        {
            return Ok(constant(body));
        }
        self.nested(body, |p| p.interp_parts(regex))
    }
    fn interp_parts(&mut self, regex: bool) -> R<E> {
        self.enter()?;
        let mut parts: Vec<E> = Vec::new();
        let mut lit = String::new();
        while let Some(c) = self.rest().chars().next() {
            let n = self.at(1);
            match c {
                '\\' => {
                    let e = self.rest()[1..].chars().next();
                    let Some(e) = e else {
                        lit.push('\\');
                        self.pos += 1;
                        break;
                    };
                    self.pos += 1 + e.len_utf8();
                    let f = match e {
                        'E' => break,
                        'Q' => Some(F::Quotemeta),
                        'U' => Some(F::Uc),
                        'L' => Some(F::Lc),
                        'u' if !regex => Some(F::Ucfirst),
                        'l' if !regex => Some(F::Lcfirst),
                        _ => None,
                    };
                    if let Some(f) = f {
                        flush(&mut lit, &mut parts);
                        let inner = self.interp_parts(regex)?;
                        parts.push(list(vec![inner], |v| K::Call(f, v))?);
                        // \u and \l do not end at \E themselves
                        if matches!(e, 'u' | 'l') {
                            break;
                        }
                    } else if regex {
                        lit.push('\\');
                        lit.push(e);
                    } else {
                        self.escape(e, &mut lit);
                    }
                }
                '$' if matches!(n, b'+' | b'-') && matches!(self.at(2), b'{' | b'[')
                    || !regex && matches!(n, b'+' | b'`' | b'\'') =>
                {
                    return Err(format!("variable ${} is not supported", n as char));
                }
                '$' if is_name_start(n)
                    || n == b'{'
                    || n == b'&'
                    || n.is_ascii_digit()
                    || n == b'#'
                        && (is_name_start(self.at(2)) || matches!(self.at(2), b'{' | b'$'))
                    || n == b'$' && is_name_start(self.at(2)) =>
                {
                    flush(&mut lit, &mut parts);
                    parts.push(self.interp_var(regex)?);
                }
                '@' if is_name_start(n) || n == b'{' || n == b'$' => {
                    flush(&mut lit, &mut parts);
                    let e = self.variable()?.0;
                    parts.push(un(K::Joined, e)?);
                }
                c => {
                    if c != BREAK {
                        lit.push(c);
                    }
                    self.pos += c.len_utf8();
                }
            }
        }
        self.nest -= 1;
        if parts.is_empty() {
            return Ok(constant(lit));
        }
        flush(&mut lit, &mut parts);
        list(parts, K::Interp)
    }
    fn escape(&mut self, e: char, lit: &mut String) {
        let r = self.rest();
        lit.push(match e {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            'f' => '\x0c',
            'a' => '\x07',
            'e' => '\x1b',
            '0' => '\0',
            'x' => {
                let (hex, n) =
                    if let Some((h, _)) = r.strip_prefix('{').and_then(|t| t.split_once('}')) {
                        (h, h.len() + 2)
                    } else {
                        let n = r.bytes().take(2).take_while(u8::is_ascii_hexdigit).count();
                        (&r[..n], n)
                    };
                self.pos += n;
                u32::from_str_radix(hex, 16)
                    .ok()
                    .and_then(char::from_u32)
                    .unwrap_or('\0')
            }
            c => c,
        });
    }
    /// `$x`, `$x[..]`, `$x->{..}` inside a string.
    fn interp_var(&mut self, regex: bool) -> R<E> {
        let name = {
            let r = &self.rest()[1..];
            &r[..r.bytes().take_while(|&c| is_word(c)).count()]
        };
        if regex && !name.is_empty() {
            // In a pattern `$x[..]` and `$x{..}` may be a class or a quantifier.
            let next = self.at(1 + name.len());
            let sigil = if next == b'[' { b'@' } else { b'%' };
            if matches!(next, b'[' | b'{') && self.lookup(sigil, name).is_none() {
                self.pos += 1 + name.len();
                return self.scalar_var(name);
            }
        }
        if self.at(1) == b'{' {
            // `${x}[..]` and `${x}{..}` in a string are the variable and text.
            let r = &self.rest()[2..];
            let name = r.split('}').next().unwrap_or_default().trim();
            if is_name_start(name.bytes().next().unwrap_or(0)) && name.bytes().all(is_word) {
                self.pos += 2 + r.find('}').map_or(0, |i| i + 1);
                return self.scalar_var(name);
            }
        }
        let (mut e, mut subscripted) = self.variable()?;
        // the next bracket in a pattern is more likely a class
        subscripted &= !regex;
        loop {
            let arrow = self.rest().starts_with("->[") || self.rest().starts_with("->{");
            if arrow {
                self.pos += 2;
            } else if !subscripted || !matches!(self.peek(), b'[' | b'{') {
                return Ok(e);
            }
            subscripted = true;
            e = self.subscript(e)?;
        }
    }

    // ---- variables ----

    fn lookup(&self, sigil: u8, name: &str) -> Option<usize> {
        self.vars
            .iter()
            .rev()
            .find(|v| v.0 == sigil && v.1 == name && v.3)
            .map(|v| v.2)
    }
    fn undeclared<T>(&self, sigil: char, name: &str) -> R<T> {
        Err(format!(
            "Global symbol \"{sigil}{name}\" requires explicit package name (did you forget to declare \"my {sigil}{name}\"?)"
        ))
    }
    fn scalar_var(&self, name: &str) -> R<E> {
        if let Some(s) = self.lookup(b'$', name) {
            return Ok(leaf(K::Slot(s)));
        }
        let c = match name {
            "_" => return Ok(leaf(K::Topic)),
            "a" => return Ok(leaf(K::SortA)),
            "b" => return Ok(leaf(K::SortB)),
            "PI" => constants::PI,
            "TWOPI" => constants::TWOPI,
            "PI_HALF" => constants::PI_HALF,
            "DEG2RAD" => constants::DEG2RAD,
            "RAD2DEG" => constants::RAD2DEG,
            "DEGRANGE" => constants::DEGRANGE,
            "SQRT2" => constants::SQRT2,
            "SQRT3" => constants::SQRT3,
            "SQRT3_HALF" => constants::SQRT3_HALF,
            _ => return self.undeclared('$', name),
        };
        Ok(constant(c))
    }
    fn container(&self, sigil: u8, name: &str) -> R<E> {
        match self.lookup(sigil, name) {
            Some(s) => Ok(leaf(K::Slot(s))),
            None => self.undeclared(sigil as char, name),
        }
    }
    /// The reference in `@$x`, `@{...}`, `$$x[..]`.
    fn deref(&mut self) -> R<E> {
        if self.peek() == b'{' {
            let w = self.src[self.pos + 1..].trim_start();
            let n = w.bytes().take_while(|&c| is_word(c)).count();
            if n > 0 && w[n..].trim_start().starts_with('}') {
                return Err("symbolic references are not allowed".into());
            }
            return self.block();
        }
        self.pos += 1;
        let w = self.peek_word();
        if w.is_empty() {
            return self.syntax();
        }
        self.pos += w.len();
        self.scalar_var(w)
    }

    #[inline(never)]
    fn variable(&mut self) -> R<(E, bool)> {
        let sigil = self.peek();
        self.pos += 1;
        let c = self.peek();
        if sigil == b'$' {
            if c == b'&' {
                self.pos += 1;
                return Ok((leaf(K::Capture(0)), false));
            }
            if c.is_ascii_digit() {
                let r = self.rest();
                let n = r.bytes().take_while(u8::is_ascii_digit).count();
                self.pos += n;
                return match r[..n].parse() {
                    Ok(i) if i > 0 => Ok((leaf(K::Capture(i)), false)),
                    _ => Err("variable $0 is not allowed".into()),
                };
            }
            if c == b'#' && (matches!(self.at(1), b'{' | b'$') || is_name_start(self.at(1))) {
                self.pos += 1;
                let e = if is_name_start(self.peek()) {
                    let w = self.peek_word();
                    self.pos += w.len();
                    self.container(b'@', w)?
                } else {
                    self.deref()?
                };
                return Ok((un(K::LastIndex, e)?, false));
            }
        }
        // `${name}` and `@{name}`
        let braced = c == b'{' && {
            let w = self.rest()[1..].trim();
            let n = w.bytes().take_while(|&c| is_word(c)).count();
            n > 0 && is_name_start(w.as_bytes()[0]) && w[n..].trim_start().starts_with('}')
        };
        if braced {
            self.pos += 1;
            self.ws();
        }
        let name = self.peek_word();
        if name.is_empty() {
            if !matches!(c, b'$' | b'{') {
                return Err(format!(
                    "variable {}{} is not allowed",
                    sigil as char,
                    self.rest().chars().next().unwrap_or(' ')
                ));
            }
            let e = self.deref()?;
            return match sigil {
                b'@' => Ok((self.slice(e)?, false)),
                b'%' => Ok((un(K::Hash, e)?, false)),
                _ if matches!(self.peek(), b'[' | b'{') => Ok((self.subscript(e)?, true)),
                _ => Err("scalar references are not supported".into()),
            };
        }
        self.pos += name.len();
        if braced {
            self.expect(b'}')?;
        }
        if self.rest().starts_with("::") {
            return Err(format!(
                "package variable {}{name}:: is not allowed",
                sigil as char
            ));
        }
        let next = self.peek();
        match sigil {
            b'$' if next == b'[' => {
                let e = self.container(b'@', name)?;
                Ok((self.subscript(e)?, true))
            }
            b'$' if next == b'{' => {
                let e = self.container(b'%', name)?;
                Ok((self.subscript(e)?, true))
            }
            b'$' => Ok((self.scalar_var(name)?, false)),
            b'@' => {
                let e = self.container(if next == b'{' { b'%' } else { b'@' }, name)?;
                Ok((self.slice(e)?, false))
            }
            _ => Ok((un(K::Hash, self.container(b'%', name)?)?, false)),
        }
    }

    fn my_decl(&mut self) -> R<E> {
        let paren = self.eat(b'(');
        let mut out = Vec::new();
        loop {
            self.ws();
            if paren && self.eat(b')') {
                break;
            }
            let sigil = self.peek();
            if paren && self.peek_word() == "undef" {
                self.pos += 5;
                out.push(None);
            } else {
                if !matches!(sigil, b'$' | b'@' | b'%') {
                    return self.syntax();
                }
                self.pos += 1;
                let name = self.peek_word();
                self.pos += name.len();
                out.push(Some((sigil, self.new_var(sigil, name)?)));
            }
            if !paren {
                break;
            }
            if !self.eat(b',') {
                self.expect(b')')?;
                break;
            }
        }
        Ok(leaf(K::My(out, paren)))
    }

    // ---- words ----

    /// Arguments of a list operator, with or without parentheses.
    fn call_args(&mut self) -> R<Vec<E>> {
        let e = if self.eat(b'(') {
            self.paren_list(b')')?
        } else if self.term_follows(true) {
            self.expr(COMMA)?
        } else {
            return Ok(Vec::new());
        };
        Ok(match e.k {
            K::List(v) => v,
            _ => vec![e],
        })
    }
    /// `BLOCK LIST` or `EXPR, LIST` of map, grep and sort.
    fn block_args(&mut self, w: &str) -> R<(Option<E>, E)> {
        let paren = self.eat(b'(');
        self.ws();
        let mut f = None;
        if self.peek() == b'{' {
            f = Some(self.block()?);
            self.eat(b',');
        } else if w != "sort" {
            f = Some(self.expr(ASSIGN)?);
            self.expect(b',')?;
        }
        let l = if self.list_end() {
            leaf(K::List(Vec::new()))
        } else {
            self.expr(COMMA)?
        };
        if paren {
            self.expect(b')')?;
        }
        Ok((f, l))
    }

    #[inline(never)]
    fn word(&mut self) -> R<(E, bool)> {
        let w = self.peek_word();
        if self.autoquoted(w.len()) {
            self.pos += w.len();
            return Ok((constant(w), false));
        }
        if matches!(w, "q" | "qq" | "qw" | "m" | "qr" | "s" | "tr" | "y")
            && let Some(e) = self.quote_op(w)?
        {
            return Ok((e, false));
        }
        self.pos += w.len();
        let e = match w {
            "my" => self.my_decl()?,
            // `not (a) || b` is `(not a) || b`
            "not" => {
                self.expect(b'(')?;
                un(K::Not, self.paren_list(b')')?)?
            }
            "map" | "grep" => {
                let (Some(f), l) = self.block_args(w)? else {
                    return self.syntax();
                };
                bin(|f, l| K::Map(w == "map", f, l), f, l)?
            }
            "sort" => {
                let (f, l) = self.block_args(w)?;
                let h = limit(l.h.max(f.as_ref().map_or(0, |f| f.h)))?;
                E {
                    k: K::Sort(f.map(Box::new), Box::new(l)),
                    h,
                }
            }
            "split" => {
                let mut a = self.call_args()?;
                if a.is_empty() || a.len() > 3 {
                    return self.syntax();
                }
                let mut sep = a.remove(0);
                let mut awk = false;
                if let K::Match(None, p, ..) = sep.k {
                    sep = *p;
                } else if matches!(&sep.k, K::Const(v) if v.eq_str(" ")) {
                    awk = true;
                }
                let h = limit(a.iter().map(|e| e.h).max().unwrap_or(0).max(sep.h))?;
                E {
                    k: K::Split(Box::new(sep), a, awk),
                    h,
                }
            }
            _ if function(w).is_some() && !self.rest().starts_with("::") => {
                let Some((f, kind)) = function(w) else {
                    return self.syntax();
                };
                self.call(f, kind)?
            }
            _ if is_forbidden(w) => return Err(format!("{w} is not allowed in expressions")),
            _ => self.bareword(w)?,
        };
        Ok((e, false))
    }
    fn call(&mut self, f: F, kind: Kind) -> R<E> {
        let args = match kind {
            Kind::List | Kind::Scalars => self.call_args()?,
            Kind::Unary | Kind::Topic => {
                let mut a = if self.eat(b'(') {
                    match self.paren_list(b')')?.k {
                        K::List(v) => v,
                        _ => Vec::new(),
                    }
                } else if self.term_follows(false) {
                    vec![self.expr(SHIFT)?]
                } else {
                    Vec::new()
                };
                if a.is_empty() && kind == Kind::Topic {
                    a.push(leaf(K::Topic));
                }
                if a.len() > 1 {
                    return Err("syntax error, too many arguments".into());
                }
                let need = matches!(
                    f,
                    F::Scalar | F::Keys | F::Values | F::Exists | F::Pop | F::Shift
                );
                if f == F::Undef && !a.is_empty() {
                    return Err("undef with an argument is not supported".into());
                }
                if need && a.is_empty() {
                    return Err("syntax error, not enough arguments".into());
                }
                a
            }
        };
        let (min, max) = match f {
            F::Atan2 => (2, 2),
            F::Index | F::Rindex => (2, 3),
            F::Substr => (2, 3),
            F::Join | F::Sprintf | F::Push | F::Unshift | F::Splice => (1, usize::MAX),
            _ => (0, usize::MAX),
        };
        if args.len() < min || args.len() > max {
            return Err("syntax error, wrong number of arguments".into());
        }
        list(args, |v| K::Call(f, v))
    }
    fn bareword(&mut self, w: &'a str) -> R<E> {
        if self.peek() == b':' && self.at(1) == b':' {
            while self.rest().starts_with("::") {
                self.pos += 2;
                self.pos += self.peek_word().len();
            }
        }
        self.ws();
        if self.peek() == b'(' {
            self.call_args()?;
            return Ok(leaf(K::NoSuchFn(w.into())));
        }
        if self.rest().starts_with("->") {
            return Err("method calls are not allowed".into());
        }
        let next = self.peek_word();
        if !next.is_empty()
            && word_op(next).is_none()
            && !matches!(next, "if" | "unless" | "for" | "foreach")
        {
            // `foo bar` is a method call in Perl
            return if function(next).is_some() || is_forbidden(next) {
                self.syntax()
            } else {
                self.pos += next.len();
                Ok(leaf(K::NoSuchFn(w.into())))
            };
        }
        self.bareword.get_or_insert(w);
        Ok(constant(w))
    }
}

fn flush(lit: &mut String, parts: &mut Vec<E>) {
    if !lit.is_empty() {
        parts.push(constant(std::mem::take(lit)));
    }
}
fn closing(open: char) -> char {
    match open {
        '(' => ')',
        '[' => ']',
        '{' => '}',
        '<' => '>',
        c => c,
    }
}
fn single_quoted(s: &str, close: char) -> String {
    let mut o = String::with_capacity(s.len());
    let mut it = s.chars().filter(|c| *c != BREAK).peekable();
    while let Some(c) = it.next() {
        if c == '\\'
            && let Some(&n) = it.peek()
            && (n == '\\' || n == close || closing(n) == close)
        {
            o.push(n);
            it.next();
        } else {
            o.push(c);
        }
    }
    o
}
fn tr_chars(s: &str) -> R<Vec<char>> {
    let mut raw: Vec<(char, bool)> = Vec::new();
    let mut it = s.chars().filter(|c| *c != BREAK);
    while let Some(c) = it.next() {
        if c == '\\' {
            raw.push((
                match it.next() {
                    Some('n') => '\n',
                    Some('t') => '\t',
                    Some(c) => c,
                    None => '\\',
                },
                true,
            ));
        } else {
            raw.push((c, false));
        }
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < raw.len() {
        let c = raw[i].0;
        if raw.get(i + 1) == Some(&('-', false))
            && let Some(&(e, _)) = raw.get(i + 2)
        {
            if e < c {
                return Err(format!(
                    "Invalid range \"{c}-{e}\" in transliteration operator"
                ));
            }
            if e as u32 - c as u32 > 4096 {
                return Err("range in transliteration operator is too long".into());
            }
            out.extend(c..=e);
            i += 3;
        } else {
            out.push(c);
            i += 1;
        }
    }
    Ok(out)
}

// ---- evaluation ----------------------------------------------------------------------------

/// Where an assignment goes.
enum Place {
    Slot(usize),
    Topic,
    Elem(V, i64),
    Key(V, SmolStr),
}

/// Element of the list of a `for` loop.
enum Alias {
    Place(Place),
    Value(V),
}
fn same_place(a: &Place, b: &Place) -> bool {
    match (a, b) {
        (Place::Slot(a), Place::Slot(b)) => a == b,
        (Place::Topic, Place::Topic) => true,
        _ => false,
    }
}
/// Whether `b` is the value `a`, rather than one assigned since.
fn same_value(a: &V, b: &V) -> bool {
    match (a, b) {
        (V::Undef, V::Undef) => true,
        (V::Num(a), V::Num(b)) => a.to_bits() == b.to_bits(),
        (V::Str(a), V::Str(b)) => a == b,
        _ => a.ptr_eq(b),
    }
}

struct Interp<'r> {
    slots: Vec<V>,
    topic: V,
    sort: (V, V),
    captures: Rc<Vec<Option<String>>>,
    fuel: usize,
    /// All containers made. They may refer to each other in any way.
    containers: Vec<V>,
    result: V,
    rand: &'r mut dyn FnMut() -> f64,
}

/// Empty every container, which breaks cycles and avoids recursion when they are dropped.
impl Drop for Interp<'_> {
    fn drop(&mut self) {
        for c in self.containers.iter().filter(|c| !c.ptr_eq(&self.result)) {
            match c {
                V::Arr(a) => a.borrow_mut().clear(),
                V::Hash(h) => h.borrow_mut().clear(),
                _ => {}
            }
        }
    }
}

/// Contents of the reference in `v`; undef counts as empty.
fn array_of(v: &V) -> R<Vec<V>> {
    match v {
        V::Arr(_) => Ok(v.list()),
        V::Undef => Ok(Vec::new()),
        _ => Err("Not an ARRAY reference".into()),
    }
}
fn to_pairs(items: Vec<V>) -> super::PHash {
    let mut h = super::PHash::new();
    let mut it = items.into_iter();
    while let Some(k) = it.next() {
        h.insert(k.str(), it.next().unwrap_or_default());
    }
    h
}
/// Units of work for reading `v`, or the elements of an array.
fn weight(v: &V) -> usize {
    match v {
        V::Str(s) => 1 + s.len() / 64,
        V::Arr(a) => 1 + a.borrow().len(),
        _ => 1,
    }
}
fn weights(v: &[V]) -> usize {
    v.iter().map(weight).sum()
}
/// Unsigned 64-bit integer for the bit operators.
fn uint(v: &V) -> u64 {
    let n = v.num();
    match v {
        V::Str(s) if n >= MAX_EXACT => s.parse().unwrap_or(n as u64),
        _ if n < 0.0 => n as i64 as u64,
        _ => n as u64,
    }
}
/// Integers above 2^53 are not exact as `f64` and become text.
fn from_uint(n: u64) -> V {
    if n as f64 >= MAX_EXACT {
        n.to_string().into()
    } else {
        V::Num(n as f64)
    }
}
const MAX_EXACT: f64 = 9_007_199_254_740_992.0;
fn boolean(b: bool) -> V {
    V::from(b)
}
fn offset(i: i64, len: usize) -> Option<usize> {
    let i = if i < 0 { i.checked_add(len as i64)? } else { i };
    usize::try_from(i).ok()
}

/// Magical string increment.
fn str_inc(s: &str) -> Option<String> {
    let digits = s.trim_start_matches(|c: char| c.is_ascii_alphabetic());
    if s.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let mut b: Vec<char> = s.chars().collect();
    let mut i = b.len();
    loop {
        if i == 0 {
            let first = match b[0] {
                '0' => '1',
                c => c,
            };
            b.insert(0, first);
            break;
        }
        i -= 1;
        match b[i] {
            'z' => b[i] = 'a',
            'Z' => b[i] = 'A',
            '9' => b[i] = '0',
            c => {
                b[i] = char::from(c as u8 + 1);
                break;
            }
        }
    }
    Some(b.into_iter().collect())
}

fn arith(op: Op, a: &V, b: &V) -> R<V> {
    let ord = |o: Option<Ordering>| o.map_or(V::Undef, |o| V::Num(f64::from(o as i8)));
    Ok(match op {
        Op::Add => V::Num(a.num() + b.num()),
        Op::Sub => V::Num(a.num() - b.num()),
        Op::Mul => V::Num(a.num() * b.num()),
        Op::Div => {
            let d = b.num();
            if d == 0.0 {
                return Err("Illegal division by zero".into());
            }
            V::Num(a.num() / d)
        }
        Op::Mod => {
            let (x, y) = (a.num().trunc(), b.num().trunc());
            if y == 0.0 {
                return Err("Illegal modulus zero".into());
            }
            if y.is_infinite() || !x.is_finite() || y.is_nan() {
                return Ok(V::Num(if y.is_infinite() && x.is_finite() {
                    x
                } else {
                    f64::NAN
                }));
            }
            let r = x % y;
            V::Num(if r != 0.0 && (r < 0.0) != (y < 0.0) {
                r + y
            } else {
                r
            })
        }
        Op::Pow => V::Num(a.num().powf(b.num())),
        Op::Shl => from_uint(uint(a).checked_shl(uint(b).min(64) as u32).unwrap_or(0)),
        Op::Shr => from_uint(uint(a).checked_shr(uint(b).min(64) as u32).unwrap_or(0)),
        Op::BitAnd => from_uint(uint(a) & uint(b)),
        Op::BitOr => from_uint(uint(a) | uint(b)),
        Op::BitXor => from_uint(uint(a) ^ uint(b)),
        Op::Lt => boolean(a.num() < b.num()),
        Op::Gt => boolean(a.num() > b.num()),
        Op::Le => boolean(a.num() <= b.num()),
        Op::Ge => boolean(a.num() >= b.num()),
        Op::Eq => boolean(a.num() == b.num()),
        Op::Ne => boolean(a.num() != b.num()),
        Op::Cmp => ord(a.num().partial_cmp(&b.num())),
        Op::SLt => boolean(a.str() < b.str()),
        Op::SGt => boolean(a.str() > b.str()),
        Op::SLe => boolean(a.str() <= b.str()),
        Op::SGe => boolean(a.str() >= b.str()),
        Op::SEq => boolean(a.str() == b.str()),
        Op::SNe => boolean(a.str() != b.str()),
        Op::SCmp => ord(Some(a.str().cmp(&b.str()))),
        _ => return Err("unsupported operator".into()),
    })
}

impl<'r> Interp<'r> {
    fn new(slots: usize, rand: &'r mut dyn FnMut() -> f64) -> Self {
        Interp {
            slots: vec![V::Undef; slots],
            topic: V::Undef,
            sort: (V::Undef, V::Undef),
            captures: Default::default(),
            fuel: FUEL,
            containers: Vec::new(),
            result: V::Undef,
            rand,
        }
    }
    fn charge(&mut self, n: usize) -> R<()> {
        match self.fuel.checked_sub(n) {
            Some(f) => {
                self.fuel = f;
                Ok(())
            }
            None => {
                self.fuel = 0;
                Err("expression needs too much time or memory".into())
            }
        }
    }
    /// Take charge of a new array or hash.
    fn container(&mut self, v: V) -> R<V> {
        self.charge(12)?;
        self.containers.push(v.clone());
        Ok(v)
    }

    fn block(&mut self, body: &[E]) -> R<V> {
        let Some((last, init)) = body.split_last() else {
            return Ok(V::Undef);
        };
        for e in init {
            self.scalar(e)?;
        }
        self.scalar(last)
    }
    fn block_list(&mut self, body: &[E], out: &mut Vec<V>) -> R<()> {
        let Some((last, init)) = body.split_last() else {
            return Ok(());
        };
        for e in init {
            self.scalar(e)?;
        }
        self.list(last, out)
    }
    fn collect(&mut self, e: &E) -> R<Vec<V>> {
        let mut v = Vec::new();
        self.list(e, &mut v)?;
        Ok(v)
    }
    fn concat(&mut self, a: &str, b: &str) -> R<V> {
        self.charge((a.len() + b.len()) / 4)?;
        Ok(V::Str(smol_str::format_smolstr!("{a}{b}")))
    }
    /// The value of the first true condition
    fn choose<'e>(&mut self, branches: &'e [(E, E)], other: &'e E) -> R<&'e E> {
        for (condition, value) in branches {
            if self.scalar(condition)?.truthy() {
                return Ok(value);
            }
        }
        Ok(other)
    }
    fn binary(&mut self, op: Op, a: &V, b: &V) -> R<V> {
        match op {
            Op::Cat => self.concat(&a.str(), &b.str()),
            Op::Rep => {
                let s = a.str();
                let n = b.num().max(0.0) as usize;
                self.charge(s.len().saturating_mul(n) / 4)?;
                Ok(s.repeat(if s.is_empty() { 0 } else { n }).into())
            }
            _ => arith(op, a, b),
        }
    }

    /// Value in scalar context.
    fn scalar(&mut self, e: &E) -> R<V> {
        self.charge(1)?;
        let v = self.scalar_value(e)?;
        if let V::Str(s) = &v
            && s.len() >= 64
        {
            self.charge(s.len() / 64)?;
        }
        Ok(v)
    }
    #[inline]
    fn scalar_value(&mut self, e: &E) -> R<V> {
        match &e.k {
            K::Const(v) => Ok(v.clone()),
            K::Slot(i) => Ok(self.slots.get(*i).cloned().unwrap_or_default()),
            K::Topic => Ok(self.topic.clone()),
            K::SortA => Ok(self.sort.0.clone()),
            K::SortB => Ok(self.sort.1.clone()),
            K::Capture(i) => Ok(self.captures.get(*i).cloned().flatten().into()),
            K::Bin(op, a, b) => {
                let a = self.scalar(a)?;
                let b = self.scalar(b)?;
                self.binary(*op, &a, &b)
            }
            K::And(a, b) => {
                let a = self.scalar(a)?;
                if a.truthy() { self.scalar(b) } else { Ok(a) }
            }
            K::Or(a, b) => {
                let a = self.scalar(a)?;
                if a.truthy() { Ok(a) } else { self.scalar(b) }
            }
            K::Dor(a, b) => {
                let a = self.scalar(a)?;
                if a.defined() { Ok(a) } else { self.scalar(b) }
            }
            K::Not(a) => Ok(boolean(!self.scalar(a)?.truthy())),
            K::Cond(branches, other) => {
                let value = self.choose(branches, other)?;
                self.scalar(value)
            }
            K::List(v) => self.block(v),
            K::Block(v) => {
                let c = self.captures.clone();
                let r = self.block(v);
                self.captures = c;
                r
            }
            K::Match(t, p, g, neg) => self.do_match(t.as_deref(), p, *g, *neg, None),
            K::Call(f, a) => self.call(*f, a),
            _ => self.scalar_rare(e),
        }
    }

    #[inline(never)]
    fn scalar_rare(&mut self, e: &E) -> R<V> {
        match &e.k {
            K::Interp(parts) => {
                let mut s = String::new();
                for p in parts {
                    let v = self.scalar(p)?.str();
                    self.charge(v.len() / 4)?;
                    s.push_str(&v);
                }
                Ok(s.into())
            }
            K::Joined(a) => {
                let v = self.collect(a)?;
                self.join(" ", &v)
            }
            K::Neg(a) => {
                let v = self.scalar(a)?;
                if let V::Str(s) = &v {
                    match s.as_bytes().first() {
                        Some(c) if is_name_start(*c) => return Ok(format!("-{s}").into()),
                        Some(b'-') if s.as_bytes().get(1).is_some_and(|&c| is_name_start(c)) => {
                            return Ok(format!("+{}", &s[1..]).into());
                        }
                        _ => {}
                    }
                }
                Ok(V::Num(-v.num()))
            }
            K::BitNot(a) => {
                let v = self.scalar(a)?;
                Ok(from_uint(!uint(&v)))
            }
            K::Xor(a, b) => {
                let a = self.scalar(a)?.truthy();
                Ok(boolean(a != self.scalar(b)?.truthy()))
            }
            K::Chain(first, rest) => {
                let mut a = self.scalar(first)?;
                for (op, b) in rest {
                    let b = self.scalar(b)?;
                    let r = arith(*op, &a, &b)?;
                    if !r.truthy() {
                        return Ok(r);
                    }
                    a = b;
                }
                Ok(boolean(true))
            }
            K::Arr(a) => match self.scalar(a)? {
                V::Undef => Ok(0.into()),
                a @ V::Arr(_) => Ok(a.len().into()),
                _ => Err("Not an ARRAY reference".into()),
            },
            K::Hash(a) => match self.scalar(a)? {
                V::Undef => Ok(0.into()),
                a @ V::Hash(_) => Ok(a.len().into()),
                _ => Err("Not a HASH reference".into()),
            },
            K::LastIndex(a) => match self.scalar(a)? {
                a @ (V::Arr(_) | V::Undef) => Ok(V::Num(a.len() as f64 - 1.0)),
                _ => Err("Not an ARRAY reference".into()),
            },
            K::Index(a, i) => {
                let a = self.scalar(a)?;
                let i = self.scalar(i)?.int();
                match &a {
                    V::Arr(_) => Ok(offset(i, a.len()).map_or(V::Undef, |i| a.at(i))),
                    V::Undef => Ok(V::Undef),
                    _ => Err("Not an ARRAY reference".into()),
                }
            }
            K::Key(h, k) => {
                let h = self.scalar(h)?;
                let k = self.scalar(k)?.str();
                match &h {
                    V::Hash(_) => Ok(h.get(&k)),
                    V::Undef => Ok(V::Undef),
                    _ => Err("Not a HASH reference".into()),
                }
            }
            K::Slice(..) | K::HashSlice(..) => Ok(self.collect(e)?.pop().unwrap_or_default()),
            K::My(v, paren) => {
                self.declare(v)?;
                match v.last() {
                    Some(Some((b'$', _))) | Some(None) | None => Ok(V::Undef),
                    _ if *paren => Ok(V::Undef),
                    _ => Ok(0.into()),
                }
            }
            K::AnonArr(a) => {
                let v = self.collect(a)?;
                self.container(V::arr(v))
            }
            K::AnonHash(a) => {
                let v = self.collect(a)?;
                self.container(V::from_hash(to_pairs(v)))
            }
            K::MakeRef(a) => match &a.k {
                K::Arr(a) | K::Hash(a) => self.scalar(a),
                K::My(v, false) if matches!(v[..], [Some((b'@' | b'%', _))]) => {
                    self.declare(v)?;
                    match v[..] {
                        [Some((_, i))] => Ok(self.slots.get(i).cloned().unwrap_or_default()),
                        _ => Ok(V::Undef),
                    }
                }
                _ => Err("scalar references are not supported".into()),
            },
            K::Range(..) => Err("the flip-flop operator is not supported".into()),
            K::Assign(l, r) => self.assign(l, r, None),
            K::OpAssign(op, l, r) => self.op_assign(*op, l, r),
            K::Inc(pre, d, a) => {
                let p = self.place(a)?;
                let old = self.load(&p);
                self.charge(weight(&old))?;
                let new = match &old {
                    V::Str(s) if *d > 0.0 && !looks_like_number(s) && !s.is_empty() => {
                        str_inc(s).map_or_else(|| V::Num(old.num() + d), V::from)
                    }
                    _ => V::Num(old.num() + d),
                };
                self.store(&p, new.clone())?;
                Ok(if *pre { new } else { old.dor(0) })
            }
            K::Subst(t, p, r, g, ret) => self.substitute(t.as_deref(), p, r, *g, *ret),
            K::Trans(t, tr) => self.transliterate(t.as_deref(), tr),
            K::NoSuchFn(n) => Err(format!(
                "Undefined subroutine &Circos::Expression::{n} called"
            )),
            K::Map(..) | K::Split(..) => Ok(self.collect(e)?.len().into()),
            K::Sort(..) => Ok(V::Undef),
            K::For(slot, l, body) => {
                // The variable is another name for each element, so changes go there.
                let mut items = Vec::new();
                self.aliases(l, &mut items)?;
                let place = slot.map_or(Place::Topic, Place::Slot);
                let mut saved = self.load(&place);
                for item in items {
                    let old = match &item {
                        Alias::Value(v) => v.clone(),
                        Alias::Place(p) if same_place(p, &place) => saved.clone(),
                        Alias::Place(p) => self.load(p),
                    };
                    self.store(&place, old.clone())?;
                    self.scalar(body)?;
                    let new = self.load(&place);
                    match &item {
                        Alias::Place(p) if !same_value(&old, &new) => {
                            if same_place(p, &place) {
                                saved = new;
                            } else {
                                self.store(p, new)?;
                            }
                        }
                        _ => {}
                    }
                }
                self.store(&place, saved)?;
                Ok(V::Undef)
            }
            _ => Err("unsupported expression".into()),
        }
    }

    /// Values in list context, appended to `out`.
    fn list(&mut self, e: &E, out: &mut Vec<V>) -> R<()> {
        match &e.k {
            K::List(v) => {
                for e in v {
                    self.list(e, out)?;
                }
                Ok(())
            }
            K::Block(v) => {
                let c = self.captures.clone();
                let r = self.block_list(v, out);
                self.captures = c;
                r
            }
            K::Cond(branches, other) => {
                let value = self.choose(branches, other)?;
                self.list(value, out)
            }
            K::And(a, b) => {
                let a = self.scalar(a)?;
                if a.truthy() {
                    self.list(b, out)
                } else {
                    out.push(a);
                    Ok(())
                }
            }
            K::Or(a, b) => {
                let a = self.scalar(a)?;
                if a.truthy() {
                    out.push(a);
                    Ok(())
                } else {
                    self.list(b, out)
                }
            }
            K::Arr(..)
            | K::Hash(..)
            | K::Slice(..)
            | K::HashSlice(..)
            | K::Range(..)
            | K::Match(..)
            | K::Map(..)
            | K::Sort(..)
            | K::Split(..)
            | K::Call(..)
            | K::My(..)
            | K::Assign(..)
            | K::For(..)
            | K::Bin(Op::Rep, ..) => self.list_rare(e, out),
            _ => {
                let v = self.scalar(e)?;
                out.push(v);
                Ok(())
            }
        }
    }

    #[inline(never)]
    fn list_rare(&mut self, e: &E, out: &mut Vec<V>) -> R<()> {
        self.charge(1)?;
        let before = out.len();
        match &e.k {
            K::Arr(a) => {
                let a = self.scalar(a)?;
                self.charge(a.len().saturating_mul(4))?;
                out.extend(array_of(&a)?);
            }
            K::Hash(a) => {
                let h = self.scalar(a)?;
                if !matches!(h, V::Hash(_) | V::Undef) {
                    return Err("Not a HASH reference".into());
                }
                for k in h.keys() {
                    out.push(V::from(&k));
                    out.push(h.get(&k));
                }
            }
            K::Slice(l, i) => {
                let l = self.collect(l)?;
                let i = self.collect(i)?;
                if !l.is_empty() {
                    out.extend(i.iter().map(|i| {
                        offset(i.int(), l.len())
                            .and_then(|i| l.get(i).cloned())
                            .unwrap_or_default()
                    }));
                }
            }
            K::HashSlice(h, k) => {
                let h = self.scalar(h)?;
                if !matches!(h, V::Hash(_) | V::Undef) {
                    return Err("Not a HASH reference".into());
                }
                let k = self.collect(k)?;
                out.extend(k.iter().map(|k| h.get(&k.str())));
            }
            K::Range(a, b) => {
                let a = self.scalar(a)?;
                let b = self.scalar(b)?;
                self.range(&a, &b, out)?;
            }
            K::Match(t, p, g, neg) => {
                let v = self.do_match(t.as_deref(), p, *g, *neg, Some(out))?;
                if *neg {
                    out.push(v);
                }
            }
            K::Map(is_map, f, l) => {
                // `$_` is another name for the element, so `s///` changes the array.
                let array = match &l.k {
                    K::Arr(a) => Some(a),
                    K::List(v) => match &v[..] {
                        [E { k: K::Arr(a), .. }] => Some(a),
                        _ => None,
                    },
                    _ => None,
                };
                let array = array.map(|a| self.scalar(a)).transpose()?;
                let items = match &array {
                    Some(a) => {
                        self.charge(a.len().saturating_mul(8))?;
                        array_of(a)?
                    }
                    None => self.collect(l)?,
                };
                let saved = std::mem::take(&mut self.topic);
                for (n, i) in items.into_iter().enumerate() {
                    self.topic = i.clone();
                    let pass = if *is_map {
                        self.list(f, out)?;
                        false
                    } else {
                        self.scalar(f)?.truthy()
                    };
                    let new = self.topic.clone();
                    if let Some(a) = &array
                        && !same_value(&i, &new)
                    {
                        self.store(&Place::Elem(a.clone(), n as i64), new.clone())?;
                    }
                    if pass {
                        out.push(new);
                    }
                }
                self.topic = saved;
            }
            K::Sort(f, l) => {
                let items = self.collect(l)?;
                out.extend(self.sort_list(f.as_deref(), items)?);
            }
            K::Split(sep, args, awk) => self.split(sep, args, *awk, out)?,
            K::Call(f, args) => self.call_list(*f, args, out)?,
            K::My(v, _) => {
                self.declare(v)?;
                out.extend(
                    v.iter()
                        .filter(|v| matches!(v, Some((b'$', _))))
                        .map(|_| V::Undef),
                );
            }
            K::Assign(l, r) => {
                self.assign(l, r, Some(out))?;
            }
            K::Bin(Op::Rep, a, b) if matches!(a.k, K::List(_)) => {
                let a = self.collect(a)?;
                let n = self.scalar(b)?.num().max(0.0) as usize;
                self.charge(a.len().saturating_mul(n).saturating_mul(4))?;
                if !a.is_empty() {
                    for _ in 0..n {
                        out.extend(a.iter().cloned());
                    }
                }
            }
            K::For(..) => {
                self.scalar(e)?;
            }
            _ => out.push(self.scalar(e)?),
        }
        self.charge(out.len().saturating_sub(before).saturating_mul(4))
    }

    fn range(&mut self, a: &V, b: &V, out: &mut Vec<V>) -> R<()> {
        let numeric = match a {
            V::Str(s) => {
                looks_like_number(s) && (s.len() == 1 || !s.starts_with('0'))
                    || s.is_empty() && b.num() != 0.0
            }
            _ => true,
        };
        if !numeric {
            let (mut s, end) = (a.str().to_string(), b.str());
            while s.len() <= end.len() {
                self.charge(1 + s.len() / 4)?;
                out.push(V::from(&s));
                if s == end {
                    break;
                }
                match str_inc(&s) {
                    Some(n) => s = n,
                    None => break,
                }
            }
            return Ok(());
        }
        let (lo, hi) = (a.num().trunc(), b.num().trunc());
        if lo.is_nan() || hi.is_nan() || lo.abs() > 9e15 || hi.abs() > 9e15 {
            return Err("Range iterator outside integer range".into());
        }
        if hi >= lo {
            self.charge(((hi - lo) as usize).saturating_mul(4))?;
            out.extend((lo as i64..=hi as i64).map(V::from));
        }
        Ok(())
    }

    /// Stable merge sort. The comparison may be inconsistent (`rand() <=> rand()`), which the
    /// standard library's sort answers with a panic.
    fn sort_list(&mut self, f: Option<&E>, mut v: Vec<V>) -> R<Vec<V>> {
        let work = weights(&v).saturating_mul(1 + v.len().max(1).ilog2() as usize);
        self.charge(work / 4)?;
        let Some(f) = f else {
            v.sort_by_key(|a| a.str());
            return Ok(v);
        };
        let saved = self.sort.clone();
        let r = merge_sort(v, |a, b| {
            self.sort = (a.clone(), b.clone());
            Ok(self.scalar(f)?.num() <= 0.0)
        });
        self.sort = saved;
        r
    }

    // ---- assignment ----

    fn declare(&mut self, v: &[Option<(u8, usize)>]) -> R<()> {
        for (sigil, i) in v.iter().flatten() {
            let new = match sigil {
                b'@' => self.container(V::arr(Vec::new()))?,
                b'%' => self.container(V::hash())?,
                _ => V::Undef,
            };
            if let Some(s) = self.slots.get_mut(*i) {
                *s = new;
            }
        }
        Ok(())
    }
    fn place(&mut self, e: &E) -> R<Place> {
        match &e.k {
            K::Slot(i) => Ok(Place::Slot(*i)),
            K::Topic => Ok(Place::Topic),
            K::My(v, _) if matches!(v[..], [Some((b'$', _))]) => {
                self.declare(v)?;
                match v[..] {
                    [Some((_, i))] => Ok(Place::Slot(i)),
                    _ => Err("Can't modify expression".into()),
                }
            }
            K::Index(a, i) => {
                let a = self.vivify(a, false)?;
                let i = self.scalar(i)?.int();
                Ok(Place::Elem(a, i))
            }
            K::Key(h, k) => {
                let h = self.vivify(h, true)?;
                let k = self.scalar(k)?.str();
                Ok(Place::Key(h, k))
            }
            // `(x) = ...`, `@{$h{x}}`
            K::List(v) | K::Block(v) if v.len() == 1 => self.place(&v[0]),
            // `($x = $y) =~ s/...//`
            K::Assign(l, _) if !is_list_target(l) => {
                self.scalar(e)?;
                match &l.k {
                    K::My(v, _) => match v[..] {
                        [Some((_, i))] => Ok(Place::Slot(i)),
                        _ => Err("Can't modify expression".into()),
                    },
                    _ => self.place(l),
                }
            }
            _ => Err("Can't modify expression in assignment".into()),
        }
    }
    /// The elements that a `for` loop goes through.
    #[inline(never)]
    fn aliases(&mut self, e: &E, out: &mut Vec<Alias>) -> R<()> {
        let before = out.len();
        let place = |p| Alias::Place(p);
        match &e.k {
            K::List(v) => {
                for e in v {
                    self.aliases(e, out)?;
                }
                return Ok(());
            }
            K::Slot(_) | K::Topic | K::Index(..) | K::Key(..) => {
                let p = self.place(e)?;
                out.push(place(p));
            }
            K::Arr(a) => {
                let a = self.vivify(a, false)?;
                self.charge(a.len().saturating_mul(4))?;
                out.extend((0..a.len()).map(|i| place(Place::Elem(a.clone(), i as i64))));
            }
            K::HashSlice(h, k) => {
                let h = self.vivify(h, true)?;
                let keys = self.collect(k)?;
                out.extend(keys.iter().map(|k| place(Place::Key(h.clone(), k.str()))));
            }
            K::Slice(l, i) => {
                let mut l1 = Vec::new();
                self.aliases(l, &mut l1)?;
                for i in self.collect(i)? {
                    let item = offset(i.int(), l1.len()).and_then(|i| l1.get(i));
                    out.push(match item {
                        Some(Alias::Place(Place::Slot(s))) => place(Place::Slot(*s)),
                        Some(Alias::Place(Place::Topic)) => place(Place::Topic),
                        Some(Alias::Place(Place::Elem(a, i))) => place(Place::Elem(a.clone(), *i)),
                        Some(Alias::Place(Place::Key(h, k))) => {
                            place(Place::Key(h.clone(), k.clone()))
                        }
                        Some(Alias::Value(v)) => Alias::Value(v.clone()),
                        None => Alias::Value(V::Undef),
                    });
                }
            }
            K::Call(F::Values, args) => {
                let h = self.operand(args.first(), true)?;
                self.charge(h.len())?;
                let keys = h.keys().into_iter();
                out.extend(keys.map(|k| place(Place::Key(h.clone(), k.as_str().into()))));
            }
            K::Call(F::Reverse, args) => {
                for a in args {
                    self.aliases(a, out)?;
                }
                out[before..].reverse();
            }
            K::Hash(h) => {
                let h = self.vivify(h, true)?;
                self.charge(h.len())?;
                for k in h.keys() {
                    out.push(Alias::Value(k.as_str().into()));
                    out.push(place(Place::Key(h.clone(), k.as_str().into())));
                }
            }
            K::Cond(branches, other) => {
                let value = self.choose(branches, other)?;
                return self.aliases(value, out);
            }
            K::Map(false, f, l) => {
                let mut items = Vec::new();
                self.aliases(l, &mut items)?;
                let saved = std::mem::take(&mut self.topic);
                for item in items {
                    self.topic = match &item {
                        Alias::Place(Place::Topic) => saved.clone(),
                        Alias::Place(p) => self.load(p),
                        Alias::Value(v) => v.clone(),
                    };
                    if self.scalar(f)?.truthy() {
                        out.push(item);
                    }
                }
                self.topic = saved;
            }
            // `for (my @y = @x)`
            K::Assign(l, _) => {
                let values = self.collect(e)?;
                match &l.k {
                    K::My(v, _) => {
                        for (sigil, i) in v.iter().flatten() {
                            match (sigil, self.slots.get(*i)) {
                                (b'$', _) => out.push(place(Place::Slot(*i))),
                                (b'@', Some(a)) => {
                                    let n = a.len() as i64;
                                    out.extend((0..n).map(|i| place(Place::Elem(a.clone(), i))));
                                }
                                _ => return Err("unsupported list of a for loop".into()),
                            }
                        }
                    }
                    K::Arr(_) | K::Slot(_) | K::Index(..) | K::Key(..) => {
                        return self.aliases(l, out);
                    }
                    _ => out.extend(values.into_iter().map(Alias::Value)),
                }
            }
            _ => out.extend(self.collect(e)?.into_iter().map(Alias::Value)),
        }
        self.charge(out.len().saturating_sub(before).saturating_mul(4))
    }
    /// The container behind `e`, created if undefined.
    fn vivify(&mut self, e: &E, hash: bool) -> R<V> {
        let v = self.scalar(e)?;
        match &v {
            V::Arr(_) if !hash => Ok(v),
            V::Hash(_) if hash => Ok(v),
            V::Undef => {
                let n = self.container(if hash { V::hash() } else { V::arr(Vec::new()) })?;
                let p = self.place(e)?;
                self.store(&p, n.clone())?;
                Ok(n)
            }
            _ => Err(format!(
                "Not {} reference",
                if hash { "a HASH" } else { "an ARRAY" }
            )),
        }
    }
    fn load(&self, p: &Place) -> V {
        match p {
            Place::Slot(i) => self.slots.get(*i).cloned().unwrap_or_default(),
            Place::Topic => self.topic.clone(),
            Place::Elem(a, i) => offset(*i, a.len()).map_or(V::Undef, |i| a.at(i)),
            Place::Key(h, k) => h.get(k),
        }
    }
    fn store(&mut self, p: &Place, v: V) -> R<()> {
        match p {
            Place::Slot(i) => {
                if let Some(s) = self.slots.get_mut(*i) {
                    *s = v;
                }
            }
            Place::Topic => self.topic = v,
            Place::Elem(a, i) => {
                let i = offset(*i, a.len())
                    .ok_or("Modification of non-creatable array value attempted")?;
                if let V::Arr(a) = a {
                    let len = a.borrow().len();
                    if i >= len {
                        self.charge((i - len).saturating_mul(4))?;
                        a.borrow_mut().resize(i + 1, V::Undef);
                    }
                    a.borrow_mut()[i] = v;
                }
            }
            Place::Key(h, k) => h.set(k, v),
        }
        Ok(())
    }

    /// Assignment. The result is the assigned value, or for a list assignment in scalar context
    /// the number of elements on the right.
    #[inline(never)]
    fn assign(&mut self, l: &E, r: &E, out: Option<&mut Vec<V>>) -> R<V> {
        if !is_list_target(l) {
            let v = self.scalar(r)?;
            let p = self.place(l)?;
            self.store(&p, v.clone())?;
            if let Some(out) = out {
                out.push(v.clone());
            }
            return Ok(v);
        }
        let values = self.collect(r)?;
        let n = values.len();
        let mut it = values.into_iter();
        let mut assigned = Vec::new();
        match &l.k {
            K::My(v, _) => {
                self.declare(v)?;
                for t in v {
                    match t {
                        None => drop(it.next()),
                        Some((b'$', i)) => {
                            let x = it.next().unwrap_or_default();
                            assigned.push(x.clone());
                            self.store(&Place::Slot(*i), x)?;
                        }
                        Some((s, i)) => {
                            let c = self.load(&Place::Slot(*i));
                            fill(&c, *s == b'%', &mut it, &mut assigned);
                        }
                    }
                }
            }
            K::Arr(a) => {
                let c = self.vivify(a, false)?;
                fill(&c, false, &mut it, &mut assigned);
            }
            K::Hash(a) => {
                let c = self.vivify(a, true)?;
                fill(&c, true, &mut it, &mut assigned);
            }
            K::HashSlice(h, k) => {
                let h = self.vivify(h, true)?;
                for k in self.collect(k)? {
                    let x = it.next().unwrap_or_default();
                    assigned.push(x.clone());
                    h.set(k.str(), x);
                }
            }
            K::List(v) => {
                for t in v {
                    match &t.k {
                        K::Arr(a) => {
                            let c = self.vivify(a, false)?;
                            fill(&c, false, &mut it, &mut assigned);
                        }
                        K::Hash(a) => {
                            let c = self.vivify(a, true)?;
                            fill(&c, true, &mut it, &mut assigned);
                        }
                        K::Call(F::Undef, _) => drop(it.next()),
                        _ => {
                            let p = self.place(t)?;
                            let x = it.next().unwrap_or_default();
                            assigned.push(x.clone());
                            self.store(&p, x)?;
                        }
                    }
                }
            }
            _ => return Err("Can't modify expression in list assignment".into()),
        }
        if let Some(out) = out {
            out.append(&mut assigned);
        }
        Ok(n.into())
    }
    fn op_assign(&mut self, op: Op, l: &E, r: &E) -> R<V> {
        let p = self.place(l)?;
        let old = self.load(&p);
        self.charge(weight(&old))?;
        let keep = match op {
            Op::OrOr => old.truthy(),
            Op::AndAnd => !old.truthy(),
            Op::DorDor => old.defined(),
            _ => false,
        };
        if keep {
            return Ok(old);
        }
        let r = self.scalar(r)?;
        let v = match op {
            Op::OrOr | Op::AndAnd | Op::DorDor => r,
            _ => self.binary(op, &old, &r)?,
        };
        self.store(&p, v.clone())?;
        Ok(v)
    }

    // ---- regular expressions ----

    fn target(&mut self, t: Option<&E>) -> R<SmolStr> {
        let s = match t {
            Some(t) => self.scalar(t)?.str(),
            None => self.topic.str(),
        };
        self.charge(20 + s.len() / 4)?;
        Ok(s)
    }
    #[inline(never)]
    fn do_match(
        &mut self,
        t: Option<&E>,
        p: &E,
        global: bool,
        neg: bool,
        out: Option<&mut Vec<V>>,
    ) -> R<V> {
        let s = self.target(t)?;
        let pat = self.scalar(p)?.str();
        let re = self.regex(&pat, &s)?;
        let Some(out) = out.filter(|_| !neg) else {
            let hit = self.search(&re, &s, 0)?.is_some();
            return Ok(boolean(hit != neg));
        };
        let mut pos = 0;
        while pos <= s.len()
            && let Some(c) = self.search(&re, &s, pos)?
        {
            pos = c[0].map_or(usize::MAX, |(a, b)| next_pos(&s, a, b));
            let text = |m: &Option<(usize, usize)>| V::from(m.map(|(a, b)| &s[a..b]));
            match &c[1..] {
                [] if global => out.push(text(&c[0])),
                [] => out.push(1.into()),
                groups => out.extend(groups.iter().map(text)),
            }
            if !global {
                break;
            }
        }
        Ok(V::Undef)
    }
    /// Compile `pat` for use on `s`.
    fn regex(&mut self, pat: &str, s: &str) -> R<Rc<Rx>> {
        rx_for(pat, s.ends_with('\n'), &mut |n| self.charge(n))
    }
    /// First match at or after `pos`; sets `$&`, `$1`, ...
    fn search(&mut self, re: &Rx, s: &str, pos: usize) -> R<Option<Spans>> {
        let c = re.search(s, pos, &mut |n| self.charge(n))?;
        if let Some(c) = &c {
            self.charge(c.len())?;
            self.captures = Rc::new(groups(s, c));
        }
        Ok(c)
    }
    /// Replace the first or all matches: result and number of matches.
    fn replace(
        &mut self,
        re: &Rx,
        s: &str,
        global: bool,
        rep: &mut dyn FnMut(&mut Self) -> R<SmolStr>,
    ) -> R<(String, usize)> {
        let (mut out, mut pos, mut last, mut count) = (String::new(), 0, 0, 0);
        while pos <= s.len()
            && let Some(c) = self.search(re, s, pos)?
        {
            let Some((a, b)) = c[0] else { break };
            count += 1;
            let r = rep(self)?;
            self.charge((r.len() + a - last) / 4)?;
            out.push_str(&s[last..a]);
            out.push_str(&r);
            last = b;
            pos = next_pos(s, a, b);
            if !global {
                break;
            }
        }
        out.push_str(&s[last..]);
        Ok((out, count))
    }

    #[inline(never)]
    fn substitute(&mut self, t: Option<&E>, p: &E, rep: &E, global: bool, ret: bool) -> R<V> {
        let place = match t {
            _ if ret => None,
            Some(t) => Some(self.place(t)?),
            None => Some(Place::Topic),
        };
        let s = match &place {
            Some(p) => self.load(p).str(),
            None => self.target(t)?,
        };
        self.charge(20 + s.len() / 4)?;
        let pat = self.scalar(p)?.str();
        let re = self.regex(&pat, &s)?;
        let (out, count) =
            self.replace(&re, &s, global, &mut |i| i.scalar(rep).map(|v| v.str()))?;
        match place {
            None => Ok(out.into()),
            Some(p) => {
                if count > 0 {
                    self.store(&p, out.into())?;
                }
                Ok(if count > 0 {
                    count.into()
                } else {
                    boolean(false)
                })
            }
        }
    }

    #[inline(never)]
    fn transliterate(&mut self, t: Option<&E>, tr: &Tr) -> R<V> {
        let s = self.target(t)?;
        self.charge(s.len().saturating_mul(tr.from.len()) / 64)?;
        let (mut out, mut count, mut last) = (String::new(), 0usize, None);
        for c in s.chars() {
            let i = if tr.complement {
                // position among the characters that are not in `from`
                tr.from.binary_search(&c).err().map(|n| c as usize - n)
            } else {
                tr.from.iter().position(|&f| f == c)
            };
            let Some(i) = i else {
                out.push(c);
                last = None;
                continue;
            };
            count += 1;
            let new = match tr.to.get(i) {
                Some(&n) => n,
                None if tr.delete => continue,
                None => tr.to.last().copied().unwrap_or(c),
            };
            if tr.squeeze && last == Some(new) {
                continue;
            }
            out.push(new);
            last = Some(new);
        }
        if tr.ret {
            return Ok(out.into());
        }
        if out != s.as_str() {
            let p = match t {
                Some(t) => self.place(t)?,
                None => Place::Topic,
            };
            self.store(&p, out.into())?;
        }
        Ok(count.into())
    }

    #[inline(never)]
    fn split(&mut self, sep: &E, args: &[E], awk: bool, out: &mut Vec<V>) -> R<()> {
        let pat = self.scalar(sep)?.str();
        let s = self.target(args.first())?;
        let limit = match args.get(1) {
            Some(l) => self.scalar(l)?.int(),
            None => 0,
        };
        let s = if awk { s.trim_start() } else { s.as_str() };
        if s.is_empty() {
            return Ok(());
        }
        let pat = match pat.as_str() {
            _ if awk => r"\s+",
            "^" => "(?m)^",
            p => p,
        };
        let re = self.regex(pat, s)?;
        let base = out.len();
        let (mut last, mut pos, mut fields) = (0, 0, 1);
        while pos <= s.len()
            && (limit <= 0 || fields < limit)
            && let Some(c) = re.search(s, pos, &mut |n| self.charge(n))?
        {
            let Some((a, b)) = c[0] else { break };
            self.charge(4 * c.len())?;
            pos = next_pos(s, a, b);
            if a == b && a == last {
                continue;
            }
            out.push(s[last..a].into());
            fields += 1;
            out.extend(c[1..].iter().map(|m| V::from(m.map(|(a, b)| &s[a..b]))));
            last = b;
        }
        out.push(s[last..].into());
        if limit == 0 {
            while out.len() > base && out.last().is_some_and(|v| v.eq_str("")) {
                out.pop();
            }
        }
        Ok(())
    }

    // ---- functions ----

    fn join(&mut self, sep: &str, v: &[V]) -> R<V> {
        let mut o = String::new();
        for (i, x) in v.iter().enumerate() {
            let x = x.str();
            self.charge(1 + (x.len() + sep.len()) / 4)?;
            if i > 0 {
                o.push_str(sep);
            }
            o.push_str(&x);
        }
        Ok(o.into())
    }
    /// Container operand of keys, values, push, pop and shift.
    fn operand(&mut self, e: Option<&E>, hash: bool) -> R<V> {
        match e.map(|e| &e.k) {
            Some(K::Hash(a)) if hash => self.vivify(a, true),
            Some(K::Arr(a)) if !hash => self.vivify(a, false),
            _ => Err(format!(
                "Type of argument must be {}",
                if hash { "hash" } else { "array" }
            )),
        }
    }

    fn call(&mut self, f: F, args: &[E]) -> R<V> {
        // Functions of a single scalar.
        let first = args.first();
        match f {
            F::Scalar => return first.map_or(Ok(V::Undef), |a| self.scalar(a)),
            F::Undef => return Ok(V::Undef),
            F::Rand => {
                let n = match first {
                    Some(a) => self.scalar(a)?.num(),
                    None => 1.0,
                };
                return Ok(V::Num((self.rand)() * if n == 0.0 { 1.0 } else { n }));
            }
            F::Abs
            | F::Int
            | F::Sqrt
            | F::Sin
            | F::Cos
            | F::Exp
            | F::Log
            | F::Hex
            | F::Oct
            | F::Length
            | F::Uc
            | F::Lc
            | F::Ucfirst
            | F::Lcfirst
            | F::Ord
            | F::Chr
            | F::Quotemeta
            | F::Defined
            | F::Ref => {
                let v = match first {
                    Some(a) => self.scalar(a)?,
                    None => V::Undef,
                };
                return self.unary_fn(f, &v);
            }
            _ => {}
        }
        self.call_rare(f, args)
    }

    #[inline(never)]
    fn unary_fn(&mut self, f: F, v: &V) -> R<V> {
        let num = |x: f64| Ok(V::Num(x));
        if matches!(f, F::Uc | F::Lc | F::Ucfirst | F::Lcfirst | F::Quotemeta) {
            self.charge(v.str().len() / 4)?;
        }
        let first = |s: &str, up: bool| -> V {
            let mut it = s.chars();
            match it.next() {
                Some(c) if up => (c.to_uppercase().collect::<String>() + it.as_str()).into(),
                Some(c) => (c.to_lowercase().collect::<String>() + it.as_str()).into(),
                None => "".into(),
            }
        };
        match f {
            F::Abs => num(v.num().abs()),
            F::Int => num(v.num().trunc()),
            F::Sin => num(v.num().sin()),
            F::Cos => num(v.num().cos()),
            F::Exp => num(v.num().exp()),
            F::Sqrt if v.num() < 0.0 => Err(format!("Can't take sqrt of {}", v.num())),
            F::Sqrt => num(v.num().sqrt()),
            F::Log if v.num() <= 0.0 => Err(format!("Can't take log of {}", v.num())),
            F::Log => num(v.num().ln()),
            F::Hex | F::Oct => {
                let s = v.str().replace('_', "").to_ascii_lowercase();
                let s = if f == F::Oct { s.trim_start() } else { &s };
                let (base, digits) = if let Some(h) = s.strip_prefix("0x").or(s.strip_prefix('x')) {
                    (16, h)
                } else if f == F::Hex {
                    (16, s)
                } else if let Some(b) = s.strip_prefix("0b").or(s.strip_prefix('b')) {
                    (2, b)
                } else {
                    (8, s.strip_prefix("0o").or(s.strip_prefix('o')).unwrap_or(s))
                };
                num(digits
                    .chars()
                    .map_while(|c| c.to_digit(base))
                    .fold(0.0, |a, d| a * f64::from(base) + f64::from(d)))
            }
            F::Length if v.is_undef() => Ok(V::Undef),
            F::Length => Ok(v.str().chars().count().into()),
            F::Uc => Ok(v.str().to_uppercase().into()),
            F::Lc => Ok(v.str().to_lowercase().into()),
            F::Ucfirst => Ok(first(&v.str(), true)),
            F::Lcfirst => Ok(first(&v.str(), false)),
            F::Ord => Ok(v.str().chars().next().map_or(0, |c| c as u32).into()),
            F::Chr => Ok(char::from_u32(v.num() as u32)
                .unwrap_or(char::REPLACEMENT_CHARACTER)
                .to_string()
                .into()),
            F::Quotemeta => Ok(quotemeta(&v.str()).into()),
            F::Defined => Ok(boolean(v.defined())),
            _ => Ok(v.ref_type().into()),
        }
    }

    #[inline(never)]
    fn call_rare(&mut self, f: F, args: &[E]) -> R<V> {
        match f {
            F::Atan2 | F::Substr | F::Index | F::Rindex => {
                let a: Vec<V> = args.iter().map(|a| self.scalar(a)).collect::<R<_>>()?;
                self.scalars_fn(f, &a)
            }
            F::Exists => match first_kind(args) {
                Some(K::Key(h, k)) => {
                    let h = self.scalar(h)?;
                    let k = self.scalar(k)?.str();
                    Ok(boolean(h.exists(&k)))
                }
                Some(K::Index(a, i)) => {
                    let a = self.scalar(a)?;
                    let i = self.scalar(i)?.int();
                    Ok(boolean(offset(i, a.len()).is_some_and(|i| i < a.len())))
                }
                _ => Err("exists argument is not a HASH or ARRAY element".into()),
            },
            F::Keys | F::Values => Ok(self.operand(args.first(), true)?.len().into()),
            F::Pop | F::Shift => match self.operand(args.first(), false)? {
                V::Arr(a) => {
                    let mut a = a.borrow_mut();
                    if f == F::Shift {
                        self.charge(a.len() / 32)?;
                    }
                    Ok(if a.is_empty() {
                        V::Undef
                    } else if f == F::Pop {
                        a.pop().unwrap_or_default()
                    } else {
                        a.remove(0)
                    })
                }
                _ => Ok(V::Undef),
            },
            F::Push | F::Unshift => {
                let c = self.operand(args.first(), false)?;
                let mut v = Vec::new();
                for a in &args[1..] {
                    self.list(a, &mut v)?;
                }
                self.charge(v.len() + if f == F::Unshift { c.len() / 32 } else { 0 })?;
                if let V::Arr(a) = &c {
                    let mut a = a.borrow_mut();
                    let at = if f == F::Push { a.len() } else { 0 };
                    a.splice(at..at, v);
                }
                Ok(c.len().into())
            }
            F::Splice => Ok(self.splice(args)?.pop().unwrap_or_default()),
            F::Reverse => {
                let mut v = Vec::new();
                for a in args {
                    self.list(a, &mut v)?;
                }
                if args.is_empty() {
                    v.push(self.topic.clone());
                }
                let s = self.join("", &v)?.str();
                Ok(s.chars().rev().collect::<String>().into())
            }
            _ => {
                let mut v = Vec::new();
                for a in args {
                    self.list(a, &mut v)?;
                }
                self.charge(weights(&v))?;
                // `split` and returned arrays give their length in scalar context.
                if matches!(f, F::StrToList | F::MakeList | F::SampleList) {
                    let mut out = Vec::new();
                    self.library_list(f, &v, &mut out)?;
                    return Ok(out.len().into());
                }
                self.library(f, &v)
            }
        }
    }

    #[inline(never)]
    fn call_list(&mut self, f: F, args: &[E], out: &mut Vec<V>) -> R<()> {
        match f {
            F::Keys | F::Values => {
                let h = self.operand(args.first(), true)?;
                self.charge(h.len())?;
                for k in h.keys() {
                    out.push(if f == F::Keys { k.into() } else { h.get(&k) });
                }
            }
            F::Splice => out.append(&mut self.splice(args)?),
            F::Reverse => {
                let mut v = Vec::new();
                for a in args {
                    self.list(a, &mut v)?;
                }
                out.extend(v.into_iter().rev());
            }
            F::StrToList | F::SampleList | F::MakeList | F::Round | F::Nearest => {
                let mut v = Vec::new();
                for a in args {
                    self.list(a, &mut v)?;
                }
                self.charge(weights(&v))?;
                self.library_list(f, &v, out)?;
            }
            _ => out.push(self.call(f, args)?),
        }
        Ok(())
    }
    /// `splice(@a, offset, length, list)`: the removed elements.
    fn splice(&mut self, args: &[E]) -> R<Vec<V>> {
        let c = self.operand(args.first(), false)?;
        let from = args.get(1).map_or(Ok(V::Undef), |a| self.scalar(a))?.int();
        let count = args.get(2).map_or(Ok(V::Undef), |a| self.scalar(a))?;
        let mut v = Vec::new();
        for a in args.iter().skip(3) {
            self.list(a, &mut v)?;
        }
        // the arguments may have changed the array
        let len = c.len();
        let from = offset(from, len)
            .ok_or("Modification of non-creatable array value attempted")?
            .min(len);
        let to = match count.opt_num() {
            None => len,
            Some(n) if n < 0.0 => offset(n as i64, len).unwrap_or(0).max(from),
            Some(n) => from.saturating_add(n as usize).min(len),
        };
        self.charge(len / 32 + v.len() + 4 * (to - from))?;
        Ok(match &c {
            V::Arr(a) => a.borrow_mut().splice(from..to, v).collect(),
            _ => Vec::new(),
        })
    }

    fn scalars_fn(&mut self, f: F, a: &[V]) -> R<V> {
        let (Some(x), Some(y)) = (a.first(), a.get(1)) else {
            return Ok(V::Undef);
        };
        if f == F::Atan2 {
            return Ok(V::Num(x.num().atan2(y.num())));
        }
        let s = x.str();
        self.charge(s.len() / 4)?;
        if f == F::Substr {
            let len = s.chars().count() as i64;
            let start = y.int();
            let from = if start < 0 {
                start.saturating_add(len)
            } else {
                start
            };
            let to = match a.get(2).filter(|l| l.defined()) {
                Some(l) if l.int() < 0 => len.saturating_add(l.int()),
                Some(l) => from.saturating_add(l.int()),
                None => len,
            };
            if from > len || from < 0 && to < 0 {
                return Ok(V::Undef);
            }
            let from = from.max(0) as usize;
            let n = (to.min(len).max(0) as usize).saturating_sub(from);
            return Ok(s.chars().skip(from).take(n).collect::<String>().into());
        }
        let t = y.str();
        let chars = |b: usize| s[..b].chars().count();
        let byte = |c: i64| {
            s.char_indices()
                .nth(c.max(0) as usize)
                .map_or(s.len(), |x| x.0)
        };
        let found = if f == F::Index {
            let from = a.get(2).map_or(0, |p| byte(p.int()));
            s[from..].find(t.as_str()).map(|i| i + from)
        } else {
            let mut to = match a.get(2) {
                Some(p) => (byte(p.int()).saturating_add(t.len())).min(s.len()),
                None => s.len(),
            };
            while !s.is_char_boundary(to) {
                to -= 1;
            }
            s[..to].rfind(t.as_str())
        };
        Ok(found.map_or(V::Num(-1.0), |i| chars(i).into()))
    }

    fn library_list(&mut self, f: F, a: &[V], out: &mut Vec<V>) -> R<()> {
        let arg = |i: usize| a.get(i).cloned().unwrap_or_default();
        match f {
            F::Round => out.extend(a.iter().map(|x| V::Num(round(x.num())))),
            F::Nearest => {
                for x in a.iter().skip(1) {
                    out.push(nearest(arg(0).num(), x.num())?);
                }
            }
            F::MakeList => match arg(0) {
                a @ V::Arr(_) => out.extend(a.list()),
                x if x.truthy() => out.push(x),
                _ => {}
            },
            F::StrToList => out.extend(
                super::split_rx(&*super::rx(r"\s*,\s*")?, &arg(0).str())
                    .into_iter()
                    .map(V::from),
            ),
            _ => {
                let mut pat = arg(0).str().to_string();
                let mut rev = false;
                if let Some(c) = super::rx(r"rev\((.+)\)")?.captures(&pat) {
                    pat = c.get(1).cloned().flatten().unwrap_or_default();
                    rev = true;
                }
                let V::Arr(_) = arg(1) else {
                    return Err("Argument to sample_list must be a list".into());
                };
                let re = self.regex(&format!("^{pat}$"), "")?;
                let mut hits: Vec<(V, Vec<String>)> = Vec::new();
                for item in arg(1).list() {
                    let s = item.str();
                    self.charge(20 + s.len() / 4)?;
                    if let Some(c) = re.search(&s, 0, &mut |n| self.charge(n))? {
                        let c = groups(&s, &c)
                            .into_iter()
                            .skip(1)
                            .map(Option::unwrap_or_default);
                        hits.push((item, c.collect()));
                    }
                }
                let hits = merge_sort(hits, |a, b| {
                    Ok::<_, String>(utils::compare_strs(&a.1, &b.1) != Ordering::Greater)
                })?;
                let n = out.len();
                out.extend(hits.into_iter().map(|h| h.0));
                if rev {
                    out[n..].reverse();
                }
            }
        }
        Ok(())
    }

    /// Functions that evaluate their arguments in list context and return a scalar.
    #[inline(never)]
    fn library(&mut self, f: F, a: &[V]) -> R<V> {
        let undef = V::Undef;
        let arg = |i: usize| a.get(i).unwrap_or(&undef);
        let n = |i: usize| arg(i).num();
        // Math::VecStat functions also accept an array reference.
        let vec = || match a.first() {
            Some(l @ V::Arr(_)) => l.list(),
            _ => a.to_vec(),
        };
        Ok(match f {
            F::Join => {
                let sep = arg(0).str();
                return self.join(&sep, a.get(1..).unwrap_or_default());
            }
            F::Sprintf => {
                let max = self.fuel.saturating_mul(4);
                let s = sprintf_max(&arg(0).str(), a.get(1..).unwrap_or_default(), max);
                self.charge(s.as_ref().map_or(usize::MAX, |s| s.1) / 4)?;
                s.map(|s| s.0).into()
            }
            F::Round => a.first().map(|x| round(x.num())).into(),
            F::Nearest => match a.get(1) {
                Some(x) => nearest(n(0), x.num())?,
                None => V::Undef,
            },
            F::Sum => vec().iter().map(V::num).sum::<f64>().into(),
            F::Average => {
                let v = vec();
                if v.is_empty() {
                    V::Undef
                } else {
                    (v.iter().map(V::num).sum::<f64>() / v.len() as f64).into()
                }
            }
            F::Min => vec()
                .into_iter()
                .reduce(|m, x| if x.num() < m.num() { x } else { m })
                .into(),
            F::Max => vec()
                .into_iter()
                .reduce(|m, x| if x.num() >= m.num() { x } else { m })
                .into(),
            F::AddThousands => utils::add_thousands_separator(&arg(0).str()).into(),
            F::CompareStr => (utils::compare_str(&arg(0).str(), &arg(1).str()) as i8 as i32).into(),
            F::DefinedAndZero => boolean(arg(0).defined() && !arg(0).truthy()),
            F::NotDefinedOrOne if arg(0).defined() => arg(0).clone(),
            F::NotDefinedOrOne => boolean(true),
            F::ExtractNumber => match super::rx(r"0*(\d+)")?.captures(&arg(0).str()) {
                Some(c) => c.get(1).cloned().flatten().into(),
                None => "".into(),
            },
            F::FirstDefined => a.iter().find(|x| x.defined()).cloned().unwrap_or_default(),
            F::IsBlank => boolean(arg(0).str().trim().is_empty()),
            F::IsComment => boolean(arg(0).str().trim_start().starts_with('#')),
            F::IsInList => {
                let x = arg(0).str();
                a.iter().skip(1).filter(|y| y.str() == x).count().into()
            }
            F::IsInteger => boolean(n(0) == n(0).trunc()),
            F::IsNumEqual if arg(0).defined() && arg(1).defined() => boolean(n(0) == n(1)),
            F::IsNumEqual => V::Undef,
            F::IsNumNotequal => match (arg(0).defined(), arg(1).defined()) {
                (false, false) => V::Undef,
                (true, true) => boolean(n(0) != n(1)),
                _ => 1.into(),
            },
            F::ListHasDefined => a.iter().filter(|x| x.defined()).count().into(),
            F::Log10 => (n(0) > 0.0).then(|| n(0).ln() / 10f64.ln()).into(),
            F::Log2 => (n(0) > 0.0).then(|| n(0).ln() / 2f64.ln()).into(),
            F::MatchString if !arg(0).defined() || !arg(1).defined() => V::Undef,
            F::MatchString => boolean(arg(0).str() == arg(1).str()),
            F::PairwiseAnd | F::PairwiseOr => {
                if (0..4).any(|i| arg(i).is_undef()) {
                    return Err("pairwise_or/pairwise_and need four defined arguments".into());
                }
                let eq = |i: usize, j: usize| arg(i).str() == arg(j).str();
                boolean(eq(0, 2) && eq(1, 3) || f == F::PairwiseOr && eq(0, 3) && eq(1, 2))
            }
            F::PutBetween if n(0) < n(1) => arg(1).clone(),
            F::PutBetween if n(0) > n(2) => arg(2).clone(),
            F::PutBetween => arg(0).clone(),
            F::Remap => remap(a)?,
            F::RemapInt => remap(a)?.num().trunc().into(),
            F::RemapRound => round(remap(a)?.num()).into(),
            F::RemapToList => remap_to_list(a)?,
            F::Replace => {
                let (s, from) = (arg(0).str(), arg(1).str());
                let re = self.regex(&format!("(?i){from}"), &s)?;
                let to = arg(2).str();
                self.replace(&re, &s, true, &mut |_| Ok(to.clone()))?
                    .0
                    .into()
            }
            F::RoundCustom => match arg(1).str().as_str() {
                _ if arg(1).is_undef() => n(0).trunc().into(),
                "round" => round(n(0)).into(),
                "floor" => n(0).floor().into(),
                "ceil" => n(0).ceil().into(),
                _ => V::Undef,
            },
            F::RoundUp if n(0) > n(0).trunc() => (1.0 + n(0).trunc()).into(),
            F::RoundUp => arg(0).clone(),
            F::SpanDistance => utils::span_distance(n(0), n(1), n(2), n(3)).into(),
            F::StripQuotes => utils::strip_quotes(&arg(0).str()).into(),
            F::ToNumber => {
                let re = super::rx(r"(?i)[-+]?(?=[.]?[0-9])[0-9]*(?:[.][0-9]*)?(?:E[-+]?[0-9]+)?")?;
                match re.captures(&arg(0).str()) {
                    Some(c) => c.first().cloned().flatten().into(),
                    None => arg(0).clone(),
                }
            }
            F::TrackR0 => sprintf("%fr", &[V::Num(n(1) + n(0) * (n(2) + n(3)))]).into(),
            F::TrackR1 => sprintf("%fr", &[V::Num(n(1) + n(0) * (n(2) + n(3)) + n(2))]).into(),
            _ => return Err("unsupported function".into()),
        })
    }
}

fn first_kind(args: &[E]) -> Option<&K> {
    args.first().map(|e| &e.k)
}
fn is_list_target(l: &E) -> bool {
    match &l.k {
        K::My(v, paren) => *paren || !matches!(v[..], [Some((b'$', _))]),
        K::Arr(_) | K::Hash(_) | K::HashSlice(..) | K::List(_) => true,
        _ => false,
    }
}
fn fill(c: &V, hash: bool, it: &mut std::vec::IntoIter<V>, assigned: &mut Vec<V>) {
    let v: Vec<V> = it.collect();
    assigned.extend(v.iter().cloned());
    match c {
        V::Arr(a) if !hash => *a.borrow_mut() = v,
        V::Hash(h) if hash => *h.borrow_mut() = to_pairs(v),
        _ => {}
    }
}

fn nearest(target: f64, x: f64) -> R<V> {
    const HALF: f64 = 0.500_000_000_000_08;
    let t = target.abs();
    if t == 0.0 {
        return Err("Illegal division by zero".into());
    }
    Ok(V::Num(if x >= 0.0 {
        t * ((x + HALF * t) / t).trunc()
    } else {
        t * ((x - HALF * t) / t).ceil()
    }))
}
fn remap(a: &[V]) -> R<V> {
    let [value, min, max, rmin, rmax, ..] = a else {
        return Err("remap needs five arguments: remap(value,min,max,remap_min,remap_max)".into());
    };
    if a[..5].iter().any(V::is_undef) {
        return Err("remap needs five defined arguments".into());
    }
    let (x, lo, hi) = (value.num(), min.num(), max.num());
    if x <= lo {
        return Ok(rmin.clone());
    }
    if x >= hi {
        return Ok(rmax.clone());
    }
    let f = (x - lo) / (hi - lo);
    Ok(V::Num(rmin.num() + f * (rmax.num() - rmin.num())))
}
fn remap_to_list(a: &[V]) -> R<V> {
    let [value, min, max, base, V::Arr(l), ..] = a else {
        return Ok(V::Undef);
    };
    let l = l.borrow();
    let (x, lo, hi) = (value.num(), min.num(), max.num());
    let last = l.len().saturating_sub(1);
    let idx = if last == 0 || x < lo {
        0
    } else if x >= hi {
        last
    } else if last <= 2 {
        last - 1
    } else {
        let r = remap(&[
            value.clone(),
            min.clone(),
            max.clone(),
            1.into(),
            last.into(),
        ])?
        .num();
        let r = match base.opt_num() {
            Some(0.0) => return Err("Illegal division by zero".into()),
            Some(b) => r.powf(1.0 / b),
            None => r,
        };
        r as usize
    };
    Ok(l.get(idx).cloned().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(e: &str) -> String {
        match eval(e, &mut || 0.6) {
            Ok(V::Undef) => "undef".into(),
            Ok(v) => v.str().to_string(),
            Err(e) if e.contains("Bareword") => "bareword".into(),
            Err(_) => "error".into(),
        }
    }
    // Expected values are from Perl 5.34 in package Circos::Expression.
    #[test]
    fn same_results_as_perl() {
        for (e, want) in [
            ("-2**2", "-4"),
            // the variable of a loop is an alias
            (
                r#"my $p=" abc "; for ($p) { s/^\s+//; s/\s+$//; } "[$p]""#,
                "[abc]",
            ),
            ("my $p='abc'; s/b/X/ for $p; $p", "aXc"),
            ("my %h=(a=>1,b=>2); $_*=2 for values %h; $h{a}+$h{b}", "6"),
            (
                "my @a=(1,2); my @b=(3); $_++ for (@a,@b); \"@a @b\"",
                "2 3 4",
            ),
            (
                "my @a=(1,2,3); for my $x (@a){ $a[2]=$a[2]+$x } \"@a\"",
                "1 2 12",
            ),
            (
                "my @a=(1,2,3); $_*=10 for grep {$_>1} @a; \"@a\"",
                "1 20 30",
            ),
            ("my @a=(1,2,3); $_*=10 for @a[0,2]; \"@a\"", "10 2 30"),
            ("my @a=(1,2); $_++ for reverse @a; \"@a\"", "2 3"),
            (
                "my @a=('a1','b'); my @b = grep { s/\\d// } @a; \"@b,@a\"",
                "a,a b",
            ),
            (
                "my @a=('a1','b'); my @b = map { s/\\d//; $_.'x' } @a; \"@b,@a\"",
                "ax bx,a b",
            ),
            (
                "my $x=join('',map {\"k$_=$_;\"} 1..2500); $x =~ /(?:^|;)k1500=(.*?)(?=;|$)/; $1",
                "1500",
            ),
            (
                "my $x=\"é \" . 'word ' x 2000; my $n=0; $n++ for $x =~ /\\b\\w+\\b/g; $n",
                "2001",
            ),
            (
                "my $n=0; for my $i (1..200) { $n++ if 'x' =~ /(?!z)\\w{200}$i/ } $n",
                "error",
            ),
            ("my $p='(?!z)[^a]' x 20000; 'b' =~ /$p/", "error"),
            (
                "my $p='(?i)' . '[\\x{0}-\\x{10ffff}]' x 1000; 'abc' =~ /$p/",
                "error",
            ),
            ("'abc' =~ /b/; \"$`\"", "error"),
            ("my $n=0; ($n++ || $n++ || $n++ || $n++) . $n", "12"),
            ("(1 && 2 && 0 && 3) . (undef // undef // 5 // 6)", "05"),
            ("1 . 2 + 3 . 4 . 5 - 1", "1544"),
            ("join '-', (0 || 0 || (3,4))", "3-4"),
            (
                "my $x=3; join '', map { $_==1 ? 'a' : $_==2 ? 'b' : $_==3 ? 'c' : 'd' } 1..4",
                "abcd",
            ),
            ("my $x=0; 1 ? 0 ? 5 : 6 : 7", "6"),
            (
                "my $x=4; unless ($x) { 1 } elsif ($x==4) { 2 } elsif ($x==5) { 3 } else { 4 }",
                "2",
            ),
            (
                "my $n=0; my @b=map { $_ } @{[ $n++, $n++ ]}; \"$n @b\"",
                "2 0 1",
            ),
            (
                "'ab cd' =~ /^(\\S{1,255}) (?!y)(\\S{0,255})$/ ? \"$1$2\" : 0",
                "abcd",
            ),
            ("'abc' =~ /^(?:(?!xyz)\\w){1,255}$/ ? 1 : 0", "1"),
            ("my $x='ab'; $x =~ s/(.)/ord($1).\" \"/ge; $x", "97 98 "),
            ("my $p='a'; 'aaa' =~ /^${p}{3}$/ ? 1 : 0", "1"),
            // look-ahead and references on long texts
            (
                "my $x='ACGT' x 2000; my @m = $x =~ /C(?=G)/g; scalar(@m)",
                "2000",
            ),
            (
                "my $x='AACC' x 1000; $x =~ s/(.)\\1+/$1/g; length($x)",
                "2000",
            ),
            // too much work
            (
                "my $p='(?i)\\p{L}' . '\\p{L}' x 100000; 'b' =~ /$p/",
                "error",
            ),
            ("'a' =~ /(?<n>a)/; \"$+{n}\"", "error"),
            ("2**-1", "0.5"),
            ("2**3**2", "512"),
            ("7 % -3", "-2"),
            ("-7 % 3", "2"),
            ("10x3", "101010"),
            ("1 . 1 + 1", "12"),
            (r#""3" . "4" + 1"#, "35"),
            ("2 x 3 + 1", "223"),
            ("3 > 2 > 1", "1"),
            ("010", "8"),
            ("1_000", "1000"),
            ("1e15+1", "1000000000000001"),
            (r#""10" + "20abc""#, "30"),
            (r#""abc" == 0"#, "1"),
            ("'a' 'b'", "error"),
            ("red", "bareword"),
            ("rgb(1,2,3)", "error"),
            ("foo bar", "error"),
            ("1/0", "error"),
            ("5%0", "error"),
            ("sqrt(-1)", "error"),
            ("log(0)", "error"),
            ("(1,2,3)[-1]", "3"),
            ("[1,2,3]->[1]", "2"),
            ("qw(a b c)[1]", "b"),
            (r#"lc "A"."B""#, "ab"),
            (r#"length "abc" == 3"#, "1"),
            (r#"join(",",'aa'..'ad')"#, "aa,ab,ac,ad"),
            (r#"join(",",'01'..'03')"#, "01,02,03"),
            (r#"join ",",map { $_ % 2 ? "o" : "e" } 1..4"#, "o,e,o,e"),
            (r#"join(",",sort { $b cmp $a } qw(b a c))"#, "c,b,a"),
            (r#"join ",", "a=1;b=2" =~ /(\w)=(\d)/g"#, "a,1,b,2"),
            (r#""abc-def" =~ /(\w+)-(\w+)/; "$2-$1""#, "def-abc"),
            (r#"my $x="a1b2"; $x =~ s/(\d)/$1*2/eg; $x"#, "a2b4"),
            (
                r#"my $x="hello"; (my $y=$x) =~ s/l+/L/; "$x $y""#,
                "hello heLo",
            ),
            (r#"my $x="hello"; $x =~ tr/a-y/b-z/; $x"#, "ifmmp"),
            (r#"join("|",split(/(,)/,"a,b,c"))"#, "a|,|b|,|c"),
            (r#"(split "_","a_b_c")[-1]"#, "c"),
            (r#"my $n = () = "abcabc" =~ /b/g; $n"#, "2"),
            (r#"my $x="Zz9"; $x++; $x"#, "AAa0"),
            (
                r#"my $r=[1,2,3]; "$r->[1] $$r[2] @$r @{$r} ${$r}[0] $#$r $#{$r}""#,
                "2 3 1 2 3 1 2 3 1 2 2",
            ),
            (r#"{hs1=>"red",hs2=>"blue"}->{hs2}"#, "blue"),
            (
                r#"my $x = 3; if ($x>5) { "a" } elsif ($x>2) { "b" } else {"c"}"#,
                "b",
            ),
            (r#""\u\LABC def\E Gh""#, "Abc def Gh"),
            (
                r#"sprintf("%03d|%-5s|%5.2f|%x|%e|%s%%", 7,"ab",3.14159,255,12345.678,"q")"#,
                "007|ab   | 3.14|ff|1.234568e+04|q%",
            ),
            (
                r#"substr("abcdef",1,3).substr("abcdef",-2).substr("abcdef",2,-1)"#,
                "bcdefcde",
            ),
            ("remap_int(5,0,10,0,9)", "4"),
            ("remap_round(5,0,10,0,9)", "5"),
            (r#"remap_to_list(5,0,10,2,["a","b","c","d","e"])"#, "b"),
            (r#"replace("hs1_abc",qr/_.*/,"")"#, "hs1"),
            ("track_r1(2,0.9,0.05,0.01)", "1.070000r"),
            (
                r#"join ",", sample_list("rev(hs(\\d+))",["hs10","hs2","mm1","hs1"])"#,
                "hs10,hs2,hs1",
            ),
            ("average([1,2,4])", "2.33333333333333"),
            (r#"my $s="a1b2"; $s =~ tr/0-9//cd; $s"#, "12"),
            (r#""a1bb2" =~ tr/0-9/_/csr"#, "_1_2"),
            (
                "my $s=0; for my $i (1..3) { foreach (1..$i) { $s+=$_ } } $s",
                "10",
            ),
            ("my $i=7; for $i (1..3) { } for my $j (1..3) { } $i", "7"),
            ("for my $i (1..3) { } $i", "error"),
            (r#"my @a=(1,2); $_*=2 for @a; "@a""#, "2 4"),
            (
                r#"my @m=([1,2],[3,4]); $m[0][1]=9; "$m[0][1]$m[1]->[0]""#,
                "93",
            ),
            ("my %h; push @{$h{x}{y}},1,2; scalar @{$h{x}{y}}", "2"),
            (
                "join ',', map { $_->[1] } sort { $a->[0] <=> $b->[0] } map { [length,$_] } qw(ccc a bb)",
                "a,bb,ccc",
            ),
            ("my %h; @h{qw(a b)}=(3,4); join ',', @h{'a','b'}", "3,4"),
            ("my $r=[1,2,3]; join ',', @$r[0,1], @{$r}[2]", "1,2,3"),
            (
                "my @x=(1..5); my @y=splice(@x,-4,2,'z'); \"@x|@y\"",
                "1 z 4 5|2 3",
            ),
            ("~~5", "5"),
            ("-1 ^ 1", "18446744073709551614"),
            ("join '|', split(//,'abc',-1)", "a|b|c|"),
            (r#"my $p="p<0.05"; $p =~ /^\Q$p\E$/ ? 1 : 0"#, "1"),
            ("5\u{2}.6", "56"),
            ("'5\u{2}.6' . \"5\u{2}.6\"", "5.65.6"),
        ] {
            assert_eq!(run(e), want, "{e}");
        }
    }
    #[test]
    fn no_access_to_the_system() {
        for e in [
            "system('ls')",
            "`ls`",
            "qx(ls)",
            "exec 'ls'",
            "open(F,'x')",
            "eval '1'",
            "-e 'x'",
            "<STDIN>",
            "glob('*')",
            "unlink 'x'",
            "$ENV{HOME}",
            "$0",
            "@ARGV",
            "&foo",
            "exit",
            "Foo->bar",
            "$x = 1",
            "require 'x'",
            "do 'x'",
            "print 1",
            "$Foo::bar",
            "@{ENV}",
        ] {
            assert_eq!(run(e), "error", "{e}");
        }
    }
    #[test]
    fn work_is_bounded() {
        let n = 100_000;
        for e in [
            "(".repeat(n),
            "-".repeat(n),
            "1+".repeat(n) + "1",
            "1?".repeat(n) + "1",
            "'a' x 1e18".into(),
            "join ',', 1..1e12".into(),
            "my @a; $a[1e12] = 1".into(),
            "my $x = 'a'; $x .= $x for 1..100; $x".into(),
            "length(sprintf('%4096d' x 1900000))".into(),
            "my @a=(1) x 400000; shift @a for 1..350000; 5".into(),
            "my $x='a' x 2e7; my $s=0; $s+=length($x) for 1..3e5; $s".into(),
            "my $x='a' x 28; $x =~ /^(a+)+\\1b$/ for 1..1e5; 1".into(),
            "my $x;".repeat(2000),
        ] {
            assert_eq!(run(&e), "error");
        }
        assert_eq!(run(&("0?1:".repeat(n) + "5")), "5");
        // deep and cyclic data
        assert_eq!(run("my $r=[1]; $r=[$r] for 1..1e5; 5"), "5");
        assert_eq!(run("my $r=[1]; push @$r,$r; scalar @$r"), "2");
        assert_eq!(run("[[1]]"), "error");
        assert_eq!(run("my @x=(1,2,3); splice(@x,@x=1); @x"), "1");
        // an inconsistent comparison
        assert_eq!(run("scalar(my @a = sort { rand() <=> .5 } 1..100)"), "100");
    }
}
