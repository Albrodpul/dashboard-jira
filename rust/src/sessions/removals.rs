//! Decides whether everything a shell command deletes is provably inside the session's own scratch or test folders.
use regex::Regex;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

const PENDING_MS: i64 = 2 * 3600000;
const REMEMBERED: usize = 400;
const TAIL_BYTES: u64 = 4 * 1024 * 1024;

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).unwrap()
}

static VARIABLE_PROMPT: LazyLock<Regex> = LazyLock::new(|| re(r"Dangerousrmoperationonpossibly-emptyvariablepath:"));
static QUOTED_COMMAND: LazyLock<Regex> = LazyLock::new(|| re(r"possibly-emptyvariablepath:.*?in`(.+?)`\(rewrite"));
static UNSURE_PROMPT: LazyLock<Regex> = LazyLock::new(|| re(r"can['’]?(?:not|t)besureitreadthiscommand.*can['’]?(?:not|t)ruleoutadangerousremoval"));
static REMOVES: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)\b(?:rm|rmdir|unlink\w*|shred|srm|trash|rimraf|rmtree|rmSync|removedirs|deleteDirectory|cleanDirectory|truncate|FileUtils)\b|remove-item|os\.remove|File::delete|Storage::|-delete\b|--delete|--remove-|fs\.rm")
});
static NAME: LazyLock<Regex> = LazyLock::new(|| re(r"^[A-Za-z_]\w*$"));
static BRACED_NAME: LazyLock<Regex> = LazyLock::new(|| re(r"^([A-Za-z_]\w*)(?::\?[\w ]*)?$"));
static ARITHMETIC: LazyLock<Regex> = LazyLock::new(|| re(r"^[\w\s+\-*/%$]*$"));
static VALUE: LazyLock<Regex> = LazyLock::new(|| re(r"^[\p{L}\p{N}_./@%+,-]+$"));
static PLAIN_PATH: LazyLock<Regex> = LazyLock::new(|| re(r"^[\p{L}\p{N}_./@%+=:, -]*$"));
static GLOB_PATH: LazyLock<Regex> = LazyLock::new(|| re(r"^[\p{L}\p{N}_./@%+=:,*?\[\]{}-]*$"));
static ZSH_FLAGS: LazyLock<Regex> = LazyLock::new(|| re(r"^\([fuokvULC@]+\)\w+$"));
static SED_SCRIPT: LazyLock<Regex> = LazyLock::new(|| re(r"^(?:[\d,$]+[pd];?)+$|^s/[^/]*/[^/]*/[gpI\d]*$|^s\|[^|]*\|[^|]*\|[gpI\d]*$|^s#[^#]*#[^#]*#[gpI\d]*$"));
static AWK_RISK: LazyLock<Regex> = LazyLock::new(|| re(r"system|getline|[>|]|^-"));
static RM_FLAGS: LazyLock<Regex> = LazyLock::new(|| re(r"^-[fRrvdiI]+$"));

const REFUSED: &str = "eval source . alias unalias trap setopt unsetopt shopt emulate function case select coproc hash enable zmodload autoload repeat foreach";
const WRAPPERS: &str = "xargs env sudo doas command exec nohup time timeout gtimeout nice builtin noglob nocorrect find parallel caffeinate stdbuf";
const SHELLS: &str = "sh bash zsh dash ksh fish";
const NAMING: &str = "export declare typeset local readonly read unset let getopts mapfile readarray printf vared integer float";
const READERS: &str = "grep egrep fgrep cat head tail wc cut tr diff cmp comm echo printf test [ [[ ] true false sleep date basename dirname realpath readlink stat du df which jq nl ls pwd seq ps lsof uptime id uname read : for shasum md5 cd";
const GIT_READERS: &str = "log show status diff grep ls-files ls-tree blame rev-parse cat-file";
const GIT_REFUSED: &str = "clean rm reset checkout restore stash switch";

fn has(list: &str, w: &str) -> bool {
    list.split(' ').any(|x| x == w)
}

#[derive(Debug, Clone, PartialEq)]
enum Part {
    Text(String, bool),
    Var(String),
    Unknown,
}

type Word = Vec<Part>;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Op {
    End,
    And,
    Or,
    Pipe,
    Background,
}

#[derive(Debug)]
struct Cmd {
    words: Vec<Word>,
    extra: Vec<Word>,
    before: Op,
    after: Op,
    depth: usize,
    list: usize,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Verdict {
    /// Something could be deleted elsewhere, or the command could not be read with certainty.
    Unknown,
    /// No removal in sight, but it runs programs whose effects are not known here.
    Runs,
    /// It only runs programs known to read, so it deletes nothing.
    Nothing,
    /// Everything it deletes is inside the allowed folders.
    Inside,
}

pub struct Roots {
    pub scratch: Option<PathBuf>,
    pub tests: Option<PathBuf>,
    pub key: Option<Regex>,
}

impl Roots {
    fn is_key(&self, name: &str) -> bool {
        self.key.as_ref().and_then(|k| k.find(name)).is_some_and(|m| m.start() == 0 && m.end() == name.len())
    }

    fn allows(&self, parent: &Path, last: &str) -> bool {
        if self.scratch.as_ref().is_some_and(|s| parent.starts_with(s)) {
            return true;
        }
        let Some(rest) = self.tests.as_ref().and_then(|t| parent.strip_prefix(t).ok()) else { return false };
        match rest.components().next() {
            Some(first) => self.is_key(&first.as_os_str().to_string_lossy()),
            None => self.is_key(last),
        }
    }
}

struct Parser {
    chars: Vec<char>,
    at: usize,
    out: Vec<Cmd>,
    lists: usize,
    background: HashSet<usize>,
    or_lists: HashSet<usize>,
}

fn word_text(w: &Word) -> String {
    w.iter().map(|p| if let Part::Text(t, _) = p { t.as_str() } else { "\u{0}" }).collect()
}

fn bare(w: &Word) -> Option<&str> {
    match w.as_slice() {
        [Part::Text(t, false)] => Some(t),
        _ => None,
    }
}

impl Parser {
    fn peek(&self, n: usize) -> Option<char> {
        self.chars.get(self.at + n).copied()
    }

    fn until(&mut self, close: &str) -> Option<String> {
        let close: Vec<char> = close.chars().collect();
        let end = (self.at..self.chars.len()).find(|&i| self.chars[i..].starts_with(&close))?;
        let text = self.chars[self.at..end].iter().collect();
        self.at = end + close.len();
        Some(text)
    }

    fn dollar(&mut self, word: &mut Word, depth: usize) -> Option<()> {
        self.at += 1;
        match self.peek(0) {
            Some('(') if self.peek(1) == Some('(') => {
                self.at += 2;
                let body = self.until("))")?;
                ARITHMETIC.is_match(&body).then_some(())?;
                word.push(Part::Unknown);
            }
            Some('(') => {
                self.at += 1;
                self.list(depth + 1, true)?;
                word.push(Part::Unknown);
            }
            Some('{') => {
                self.at += 1;
                let body = self.until("}")?;
                if let Some(m) = BRACED_NAME.captures(&body) {
                    word.push(Part::Var(m[1].to_string()));
                } else {
                    if body.contains(['=', '`', '\'', '"', '{', '\\', '~']) || body.contains("$(") || (body.starts_with('(') && !ZSH_FLAGS.is_match(&body)) {
                        return None;
                    }
                    word.push(Part::Unknown);
                }
            }
            Some(c) if c.is_ascii_alphabetic() || c == '_' => {
                let mut name = String::new();
                while let Some(c) = self.peek(0).filter(|c| c.is_ascii_alphanumeric() || *c == '_') {
                    name.push(c);
                    self.at += 1;
                }
                if matches!(self.peek(0), Some('[') | Some(':')) {
                    word.push(Part::Unknown);
                } else {
                    word.push(Part::Var(name));
                }
            }
            Some(c) if c.is_ascii_digit() || "@*?!#$-".contains(c) => {
                self.at += 1;
                word.push(Part::Unknown);
            }
            Some('\'') | Some('"') | Some('[') => {
                if self.peek(0) != Some('"') {
                    return None;
                }
                word.push(Part::Text("$".into(), true));
            }
            _ => word.push(Part::Text("$".into(), true)),
        }
        Some(())
    }

    fn word(&mut self, depth: usize) -> Option<Word> {
        let mut word: Word = Vec::new();
        let push = |word: &mut Word, c: char, quoted: bool| match word.last_mut() {
            Some(Part::Text(t, q)) if *q == quoted => t.push(c),
            _ => word.push(Part::Text(c.to_string(), quoted)),
        };
        while let Some(c) = self.peek(0) {
            match c {
                ' ' | '\t' | '\n' | ';' | '&' | '|' | ')' | '<' | '>' => break,
                '(' | '`' | '\r' => return None,
                '\\' => {
                    let next = self.peek(1)?;
                    self.at += 2;
                    if next != '\n' {
                        push(&mut word, next, true);
                    }
                }
                '\'' => {
                    self.at += 1;
                    let body = self.until("'")?;
                    word.push(Part::Text(body, true));
                }
                '"' => {
                    self.at += 1;
                    word.push(Part::Text(String::new(), true));
                    loop {
                        match self.peek(0)? {
                            '"' => {
                                self.at += 1;
                                break;
                            }
                            '`' => return None,
                            '\\' => {
                                let next = self.peek(1)?;
                                self.at += 2;
                                if !"$`\"\\\n".contains(next) {
                                    push(&mut word, '\\', true);
                                }
                                if next != '\n' {
                                    push(&mut word, next, true);
                                }
                            }
                            '$' if self.peek(1) == Some('"') => {
                                self.at += 1;
                                push(&mut word, '$', true);
                            }
                            '$' if matches!(self.peek(1), Some('\'') | Some('[')) => return None,
                            '$' => self.dollar(&mut word, depth)?,
                            c => {
                                self.at += 1;
                                push(&mut word, c, true);
                            }
                        }
                    }
                }
                '$' if matches!(self.peek(1), Some('"')) => return None,
                '$' => self.dollar(&mut word, depth)?,
                c => {
                    self.at += 1;
                    push(&mut word, c, false);
                }
            }
        }
        Some(word)
    }

    fn heredocs(&mut self, waiting: &mut Vec<(String, bool, bool)>) -> Option<()> {
        for (end, dash, quoted) in waiting.drain(..) {
            loop {
                if self.at >= self.chars.len() {
                    return None;
                }
                let stop = (self.at..self.chars.len()).find(|&i| self.chars[i] == '\n').unwrap_or(self.chars.len());
                let line: String = self.chars[self.at..stop].iter().collect();
                self.at = (stop + 1).min(self.chars.len());
                if (if dash { line.trim_start_matches('\t') } else { &line }) == end {
                    break;
                }
                if REMOVES.is_match(&line) || (!quoted && (line.contains("$(") || line.contains('`'))) {
                    return None;
                }
            }
        }
        Some(())
    }

    /// Reads commands up to the end of the text, or to the `)` that closes this level.
    fn list(&mut self, depth: usize, nested: bool) -> Option<()> {
        let mut blocks = 0usize;
        let mut words: Vec<Word> = Vec::new();
        let mut extra: Vec<Word> = Vec::new();
        let mut before = Op::End;
        let mut closed = false;
        let mut waiting: Vec<(String, bool, bool)> = Vec::new();
        self.lists += 1;
        let mut list = self.lists;
        loop {
            while matches!(self.peek(0), Some(' ') | Some('\t')) || (self.peek(0) == Some('\\') && self.peek(1) == Some('\n')) {
                self.at += if self.peek(0) == Some('\\') { 2 } else { 1 };
            }
            let c = self.peek(0);
            let redirect = matches!(c, Some('<') | Some('>')) || (c == Some('&') && self.peek(1) == Some('>'));
            let op = match c {
                None if nested => return None,
                None => Some((Op::End, 0)),
                Some(')') if nested => Some((Op::End, 1)),
                Some(')') => return None,
                Some('\n') => Some((Op::End, 1)),
                Some(';') if self.peek(1) == Some(';') => return None,
                Some(';') => Some((Op::End, 1)),
                Some('&') if redirect => None,
                Some('&') if self.peek(1) == Some('&') => Some((Op::And, 2)),
                Some('&') if matches!(self.peek(1), Some('|') | Some('!')) => return None,
                Some('&') => Some((Op::Background, 1)),
                Some('|') if self.peek(1) == Some('|') => Some((Op::Or, 2)),
                Some('|') if self.peek(1) == Some('&') => Some((Op::Pipe, 2)),
                Some('|') => Some((Op::Pipe, 1)),
                _ => None,
            };
            if let Some((op, size)) = op {
                self.at += size;
                let finished = std::mem::take(&mut words);
                let had = !finished.is_empty() || closed;
                self.command(finished, std::mem::take(&mut extra), (before, op), depth, &mut blocks, list)?;
                closed = false;
                match op {
                    Op::Or => {
                        self.or_lists.insert(list);
                    }
                    Op::Background => {
                        self.background.insert(list);
                    }
                    _ => {}
                }
                let continues = c == Some('\n') && !had && matches!(before, Op::And | Op::Or | Op::Pipe);
                if matches!(op, Op::End | Op::Background) && !continues {
                    self.lists += 1;
                    list = self.lists;
                }
                if !continues {
                    before = op;
                }
                if c == Some('\n') {
                    self.heredocs(&mut waiting)?;
                }
                if c.is_none() || (c == Some(')') && nested) {
                    return (blocks == 0 && waiting.is_empty()).then_some(());
                }
                continue;
            }
            if redirect {
                if c == Some('&') {
                    self.at += 1;
                }
                let mut sign = String::new();
                while let Some(x) = self.peek(0).filter(|x| "<>".contains(*x)) {
                    sign.push(x);
                    self.at += 1;
                }
                if sign == "<<" {
                    let dash = self.peek(0) == Some('-');
                    if dash {
                        self.at += 1;
                    }
                    while self.peek(0) == Some(' ') {
                        self.at += 1;
                    }
                    let end = self.word(depth)?;
                    if end.is_empty() || end.iter().any(|p| !matches!(p, Part::Text(..))) {
                        return None;
                    }
                    waiting.push((word_text(&end), dash, end.iter().any(|p| matches!(p, Part::Text(_, true)))));
                    continue;
                }
                if !["<", ">", ">>", "<<<", "<>"].contains(&sign.as_str()) {
                    return None;
                }
                if matches!(self.peek(0), Some('&') | Some('|')) {
                    self.at += 1;
                }
                while matches!(self.peek(0), Some(' ') | Some('\t')) {
                    self.at += 1;
                }
                let target = self.word(depth)?;
                if target.is_empty() {
                    return None;
                }
                extra.push(target);
                continue;
            }
            if c == Some('(') {
                if self.peek(1) == Some('(') || closed || words.iter().any(|w| !bare(w).is_some_and(|t| has("if while until then do else elif ! {", t))) {
                    return None;
                }
                self.command(std::mem::take(&mut words), Vec::new(), (before, Op::End), depth, &mut blocks, list)?;
                self.at += 1;
                self.list(depth + blocks + 1, true)?;
                closed = true;
                continue;
            }
            if c == Some('#') {
                let rest: String = self.chars[self.at..].iter().take_while(|x| **x != '\n').collect();
                if !words.is_empty() || REMOVES.is_match(&rest) {
                    return None;
                }
                self.at += rest.chars().count();
                continue;
            }
            if closed {
                return None;
            }
            let word = self.word(depth)?;
            if matches!(self.peek(0), Some('<') | Some('>')) && bare(&word).is_some_and(|t| t.chars().all(|x| x.is_ascii_digit())) {
                continue;
            }
            words.push(word);
        }
    }

    fn command(&mut self, mut words: Vec<Word>, extra: Vec<Word>, (before, after): (Op, Op), depth: usize, blocks: &mut usize, list: usize) -> Option<()> {
        while let Some(first) = words.first().and_then(bare) {
            match first {
                "if" | "while" | "until" | "{" => *blocks += 1,
                "then" | "do" | "else" | "elif" | "!" => {}
                "fi" | "done" | "}" => {
                    *blocks = blocks.checked_sub(1)?;
                    if words.len() > 1 {
                        return None;
                    }
                }
                "for" => *blocks += 1,
                _ => break,
            }
            if first == "for" {
                break;
            }
            words.remove(0);
        }
        if !words.is_empty() || !extra.is_empty() {
            self.out.push(Cmd { words, extra, before, after, depth: depth + *blocks, list });
        }
        Some(())
    }
}

#[derive(Clone)]
struct Known {
    value: String,
    only_list: Option<usize>,
}

struct Reader<'a> {
    roots: &'a Roots,
    vars: HashMap<String, Known>,
    poisoned: HashSet<String>,
    cwd: Option<PathBuf>,
    next_cwd: Option<(usize, Option<PathBuf>)>,
    removals: usize,
    moves: bool,
    only_reads: bool,
}

/// Whether a program, with these arguments, can only read. Unknown values come as text with a NUL.
fn reads(name: &str, args: &[String]) -> bool {
    let base = name.strip_prefix("/usr/bin/").or_else(|| name.strip_prefix("/bin/")).unwrap_or(name);
    let known = args.iter().all(|a| !a.contains('\u{0}'));
    let options = |allowed: &[&str]| args.iter().filter(|a| a.starts_with('-')).all(|a| allowed.contains(&a.as_str()));
    match base {
        "sort" => known && !args.iter().any(|a| a.starts_with("-o") || a.starts_with("--") || (a.starts_with('-') && a.contains('o'))),
        "uniq" => known && args.iter().all(|a| a.starts_with('-')),
        "rg" => !args.iter().any(|a| a.starts_with("--pre") || a.starts_with("--hostname-bin")),
        "find" => known && !args.iter().any(|a| ["-exec", "-ok", "-delete", "-fprint", "-fls"].iter().any(|x| a.starts_with(x))),
        "sed" => options(&["-n", "-E", "-r"]) && args.iter().find(|a| !a.starts_with('-')).is_some_and(|s| SED_SCRIPT.is_match(s)),
        "awk" => args.first().is_some_and(|a| !a.contains('\u{0}') && !AWK_RISK.is_match(a)),
        "git" => {
            let rest = if args.first().is_some_and(|a| a == "-C") { args.get(2..).unwrap_or(&[]) } else { args };
            rest.first().is_some_and(|s| has(GIT_READERS, s)) && !rest.iter().any(|a| a.starts_with("--output") || a.starts_with("--ext-diff") || a.starts_with("--textconv") || a.starts_with("--open") || a.starts_with("-O"))
        }
        _ => has(READERS, base),
    }
}

fn assignment(w: &Word) -> Option<(String, Word)> {
    let Some(Part::Text(t, false)) = w.first() else { return None };
    let (name, rest) = t.split_once('=')?;
    if !NAME.is_match(name) {
        return if NAME.is_match(name.trim_end_matches('+')) { Some((name.trim_end_matches('+').into(), vec![Part::Unknown])) } else { None };
    }
    let mut value: Word = Vec::new();
    if !rest.is_empty() {
        value.push(Part::Text(rest.into(), false));
    }
    value.extend(w[1..].iter().cloned());
    Some((name.into(), value))
}

impl Reader<'_> {
    fn text(&self, w: &Word, list: usize) -> Option<String> {
        let mut out = String::new();
        for p in w {
            match p {
                Part::Text(t, _) => out.push_str(t),
                Part::Var(name) => out.push_str(self.value(name, list)?),
                Part::Unknown => return None,
            }
        }
        Some(out)
    }

    fn value(&self, name: &str, list: usize) -> Option<&str> {
        if self.poisoned.contains(name) {
            return None;
        }
        self.vars.get(name).filter(|k| k.only_list.is_none_or(|l| l == list)).map(|k| k.value.as_str())
    }

    fn path(&self, w: &Word, list: usize) -> Option<PathBuf> {
        if w.iter().any(|p| matches!(p, Part::Text(t, quoted) if !(if *quoted { &PLAIN_PATH } else { &GLOB_PATH }).is_match(t))) {
            return None;
        }
        let text = self.text(w, list)?;
        if text.is_empty() || text.contains("..") {
            return None;
        }
        if text.starts_with('/') {
            return Some(PathBuf::from(text));
        }
        if !text.starts_with(|c: char| c.is_alphanumeric() || "_.*?[{".contains(c)) {
            return None;
        }
        Some(self.cwd.as_ref()?.join(text))
    }

    fn removable(&self, w: &Word, list: usize) -> bool {
        let Some(path) = self.path(w, list) else { return false };
        let full = path.to_string_lossy().to_string();
        let trailing = full.ends_with('/');
        let full = full.trim_end_matches('/');
        let Some((parent, last)) = full.rsplit_once('/') else { return false };
        let globs = |s: &str| s.contains(['*', '?', '[', ']', '{', '}']);
        if last.is_empty() || last == "." || globs(parent) || (last.starts_with('.') && globs(last)) {
            return false;
        }
        if trailing && (globs(last) || Path::new(full).is_symlink()) {
            return false;
        }
        std::fs::canonicalize(if parent.is_empty() { "/" } else { parent }).is_ok_and(|p| self.roots.allows(&p, last))
    }

    fn remove(&mut self, targets: &[Word], list: usize, flags: &Regex) -> Option<()> {
        let mut options = true;
        let mut count = 0;
        for w in targets {
            let literal = bare(w).unwrap_or("");
            if options && literal == "--" {
                options = false;
            } else if options && literal.starts_with('-') {
                flags.is_match(literal).then_some(())?;
            } else {
                self.removable(w, list).then_some(())?;
                count += 1;
            }
        }
        self.removals += count;
        Some(())
    }

    fn change_folder(&mut self, c: &Cmd, args: &[Word], simple: bool, or_list: bool) {
        self.next_cwd = None;
        let target = if let [one] = args { self.path(one, c.list).filter(|p| p.is_absolute() && !p.to_string_lossy().contains(['*', '?', '[', '{'])) } else { None };
        if !simple || c.depth > 0 {
            self.cwd = None;
            return;
        }
        let exists = target.as_ref().is_some_and(|t| t.is_dir());
        if c.before == Op::End && exists {
            self.cwd = target;
        } else {
            self.next_cwd = Some((c.list, None));
            self.cwd = if or_list { None } else { target };
        }
    }

    fn run(&mut self, c: &Cmd, background: bool, or_list: bool) -> Option<()> {
        if let Some((list, after)) = self.next_cwd.clone()
            && list != c.list
        {
            self.cwd = after;
            self.next_cwd = None;
        }
        let simple = c.before != Op::Pipe && c.after != Op::Pipe && !background;
        if c.words.iter().chain(&c.extra).any(|w| w.iter().any(|p| matches!(p, Part::Text(t, true) if t.contains('\u{0}')))) {
            return None;
        }
        if c.extra.iter().any(|w| REMOVES.is_match(&word_text(w))) {
            return None;
        }
        if !c.extra.iter().all(|w| self.text(w, c.list).is_some_and(|t| t == "/dev/null" || t == "-" || t.chars().all(|x| x.is_ascii_digit())) || self.removable(w, c.list)) {
            self.only_reads = false;
        }
        let mut words = c.words.as_slice();
        let mut set: Vec<(String, Word)> = Vec::new();
        while let Some(a) = words.first().and_then(assignment) {
            if REMOVES.is_match(&word_text(&words[0])) {
                return None;
            }
            set.push(a);
            words = &words[1..];
        }
        let Some(first) = words.first() else {
            for (name, value) in set {
                if name == "PATH" || name == "path" || name == "fpath" || name.starts_with("GIT_") || name.contains("PAGER") {
                    self.only_reads = false;
                }
                let settled = matches!(c.before, Op::End | Op::Background);
                let value = value.iter().all(|p| !matches!(p, Part::Text(t, false) if t.contains(['*', '?', '[', '{', '~']))).then(|| self.text(&value, c.list)).flatten().filter(|v| VALUE.is_match(v));
                match value {
                    Some(v) if simple && c.depth == 0 && (settled || !or_list) => {
                        let better = self.vars.get(&name).is_none_or(|k| k.only_list.is_some());
                        if better {
                            self.vars.insert(name, Known { value: v, only_list: if settled { None } else { Some(c.list) } });
                        }
                    }
                    _ => {
                        self.poisoned.insert(name);
                    }
                }
            }
            return Some(());
        };
        let name = self.text(first, c.list)?;
        if name.is_empty() || name.contains(char::is_whitespace) || has(REFUSED, &name) {
            return None;
        }
        let base = name.rsplit('/').next().unwrap_or("").to_string();
        let args = &words[1..];
        if ["rm", "rmdir", "unlink"].contains(&base.as_str()) {
            if name != base && !["/bin", "/usr/bin"].contains(&name.trim_end_matches(&format!("/{base}"))) {
                return None;
            }
            return self.remove(args, c.list, &RM_FLAGS);
        }
        if name == "cd" {
            self.change_folder(c, args, simple, or_list);
            return Some(());
        }
        if name == "pushd" || name == "popd" || name == "chdir" {
            self.cwd = None;
            self.next_cwd = None;
            return Some(());
        }
        let texts: Vec<Option<String>> = args.iter().map(|w| self.text(w, c.list)).collect();
        let loose: Vec<String> = args.iter().zip(&texts).map(|(w, t)| t.clone().unwrap_or_else(|| word_text(w))).collect();
        if REMOVES.is_match(&base) || loose.iter().any(|t| REMOVES.is_match(t)) {
            return None;
        }
        if !set.is_empty() || !reads(&name, &loose) {
            self.only_reads = false;
        }
        if has(WRAPPERS, &base) && texts.iter().any(Option::is_none) {
            return None;
        }
        if loose.iter().any(|t| has(SHELLS, t.rsplit('/').next().unwrap_or("")) || has("eval source", t)) {
            return None;
        }
        if has(SHELLS, &base) && !texts.first().and_then(|t| t.as_deref()).is_some_and(|t| !t.is_empty() && !t.starts_with(['-', '+'])) {
            return None;
        }
        if base == "ln" || base == "mv" || loose.iter().any(|t| has("ln mv", t.rsplit('/').next().unwrap_or(""))) {
            self.moves = true;
        }
        if base == "git" {
            return self.git(args, &loose, c.list);
        }
        Some(())
    }

    fn git(&mut self, args: &[Word], loose: &[String], list: usize) -> Option<()> {
        let mut i = 0;
        while loose.get(i).is_some_and(|a| a.starts_with('-')) {
            i += if ["-C", "-c"].contains(&loose[i].as_str()) { 2 } else { 1 };
        }
        let sub = loose.get(i).map(String::as_str).unwrap_or("");
        if has(GIT_REFUSED, sub) || sub.contains('\u{0}') {
            return None;
        }
        if sub != "worktree" {
            return Some(());
        }
        match loose.get(i + 1).map(String::as_str) {
            Some("list") | Some("add") => Some(()),
            Some("remove") if i == 0 => self.remove(&args[2..], list, &GIT_FLAGS),
            _ => None,
        }
    }
}

static GIT_FLAGS: LazyLock<Regex> = LazyLock::new(|| re(r"^(?:-f|--force)$"));

pub fn verify(command: &str, cwd: Option<&str>, roots: &Roots) -> Verdict {
    let mut p = Parser { chars: command.chars().collect(), at: 0, out: Vec::new(), lists: 0, background: HashSet::new(), or_lists: HashSet::new() };
    if command.contains(['\u{0}', '\r']) || p.list(0, false).is_none() {
        return Verdict::Unknown;
    }
    let mut poisoned: HashSet<String> = HashSet::new();
    let mut first: HashMap<String, Word> = HashMap::new();
    for c in &p.out {
        let assigned = c.words.iter().take_while(|w| assignment(w).is_some()).count();
        for (name, value) in c.words[..assigned].iter().filter_map(assignment) {
            if ["IFS", "CDPATH"].contains(&name.as_str()) {
                return Verdict::Unknown;
            }
            let odd = ["RANDOM", "SECONDS", "LINENO", "PWD", "OLDPWD", "path", "PATH", "HOME"].contains(&name.as_str());
            let changed = first.get(&name).is_some_and(|v| *v != value);
            if odd || changed || assigned < c.words.len() || c.depth > 0 {
                poisoned.insert(name.clone());
            }
            first.entry(name).or_insert(value);
        }
        let rest: Vec<String> = c.words[assigned..].iter().map(word_text).collect();
        if rest.first().is_some_and(|n| n == "for" || has(NAMING, n)) {
            if rest.iter().skip(1).any(|a| a.starts_with("IFS") || a.starts_with("CDPATH") || (rest[0] != "printf" && rest[0] != "for" && a.contains('\u{0}') && !a.contains('='))) {
                return Verdict::Unknown;
            }
            poisoned.extend(rest.iter().skip(1).map(|a| a.split(['=', '+', '?']).next().unwrap_or("").to_string()));
        }
    }
    let mut r = Reader { roots, vars: HashMap::new(), poisoned, cwd: cwd.map(PathBuf::from).filter(|c| c.is_absolute()), next_cwd: None, removals: 0, moves: false, only_reads: true };
    for c in &p.out {
        if r.run(c, p.background.contains(&c.list), p.or_lists.contains(&c.list)).is_none() {
            return Verdict::Unknown;
        }
    }
    match (r.removals, r.moves) {
        (0, _) if r.only_reads => Verdict::Nothing,
        (0, _) => Verdict::Runs,
        (_, true) => Verdict::Unknown,
        _ => Verdict::Inside,
    }
}

/// Claude Code names the scratch folder of a conversation after a hash of its id.
pub fn scratch_name(conversation: &str) -> String {
    let hash = Sha256::digest(conversation.as_bytes());
    let mut head = [0u8; 8];
    head.copy_from_slice(&hash[..8]);
    format!("{:012}", u64::from_be_bytes(head) % 1_000_000_000_000)
}

fn scratch_of(conversation: &str) -> Option<PathBuf> {
    let name = scratch_name(conversation);
    let mut found: Vec<PathBuf> = std::fs::read_dir("/private/tmp").ok()?.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("claude-")).map(|e| e.path().join("s").join(&name).join("scratchpad")).filter_map(|p| std::fs::canonicalize(&p).ok().filter(|c| *c == p)).collect();
    if found.len() == 1 { found.pop() } else { None }
}

fn roots_of(conversation: &str) -> Roots {
    let project = crate::core::config::main_project();
    let tests = project.root.as_ref().and_then(|r| std::fs::canonicalize(r).ok()).map(|r| r.join("pruebas")).filter(|t| std::fs::canonicalize(t).is_ok_and(|c| c == *t));
    Roots { scratch: scratch_of(conversation), tests, key: project.key_regex_global() }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Launched {
    conversation: String,
    id: String,
    tool: String,
    command: String,
    cwd: Option<String>,
    at: i64,
}

static LAUNCHED: LazyLock<Mutex<Vec<Launched>>> = LazyLock::new(|| Mutex::new(Vec::new()));

/// The permission hook reports every command before Claude Code can ask about it.
pub fn remember(event: &Value) {
    let text = |k: &str| event.get(k).and_then(Value::as_str).map(String::from);
    let command = event.get("tool_input").and_then(|i| i.get("command")).and_then(Value::as_str);
    let (Some(conversation), Some(command)) = (text("session_id"), command) else { return };
    let mut all = LAUNCHED.lock().unwrap_or_else(|e| e.into_inner());
    all.push(Launched { conversation, id: text("tool_use_id").unwrap_or_default(), tool: text("tool_name").unwrap_or_default(), command: command.into(), cwd: text("cwd"), at: crate::core::time::now_ms() });
    let extra = all.len().saturating_sub(REMEMBERED);
    all.drain(..extra);
}

fn read_transcript(body: &str, conversation: &str, since: i64, launched: &mut Vec<Launched>, finished: &mut HashSet<String>) {
    for line in body.lines().filter(|l| l.contains("tool_use")) {
        let Ok(entry) = serde_json::from_str::<Value>(line) else { continue };
        let at = entry.get("timestamp").and_then(Value::as_str).and_then(crate::core::time::parse).unwrap_or(0);
        for block in entry.get("message").and_then(|m| m.get("content")).and_then(Value::as_array).into_iter().flatten() {
            let text = |k: &str| block.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            match text("type").as_str() {
                "tool_result" => {
                    finished.insert(text("tool_use_id"));
                }
                "tool_use" if at >= since => {
                    let Some(command) = block.get("input").and_then(|i| i.get("command")).and_then(Value::as_str) else { continue };
                    launched.push(Launched { conversation: conversation.into(), id: text("id"), tool: text("name"), command: command.into(), cwd: entry.get("cwd").and_then(Value::as_str).map(String::from), at });
                }
                _ => {}
            }
        }
    }
}

fn unfinished(conversation: &str) -> Option<Vec<Launched>> {
    let since = crate::core::time::now_ms() - PENDING_MS;
    let main = crate::sessions::registry::transcript_of(conversation)?;
    let mut files = vec![main.clone()];
    let agents = main.parent()?.join(conversation).join("subagents");
    let recent = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).is_some_and(|d| d.as_millis() as i64 >= since);
    files.extend(walkable(&agents).into_iter().filter(|p| recent(p)));
    let mut launched: Vec<Launched> = LAUNCHED.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|l| l.conversation == conversation && l.at >= since).cloned().collect();
    let mut finished = HashSet::new();
    for f in files {
        let (body, _) = crate::sessions::conversation::read_tail(&f, TAIL_BYTES)?;
        let mut own = Vec::new();
        read_transcript(&body, conversation, since, &mut own, &mut finished);
        for l in own {
            if !launched.iter().any(|x| x.id == l.id) {
                launched.push(l);
            }
        }
    }
    launched.retain(|l| !finished.contains(&l.id));
    Some(launched)
}

fn walkable(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            out.extend(walkable(&p));
        } else if p.extension().is_some_and(|x| x == "jsonl") {
            out.push(p);
        }
    }
    out
}

fn squeeze(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

pub fn asks_about_a_removal(prompt: &str) -> bool {
    let text = squeeze(prompt);
    VARIABLE_PROMPT.is_match(&text) || UNSURE_PROMPT.is_match(&text)
}

fn all_inside(prompt: &str, waiting: &[Launched], roots: &Roots) -> bool {
    let text = squeeze(prompt);
    let quoted = QUOTED_COMMAND.captures(&text).map(|m| m[1].split('…').next().unwrap_or("").to_string()).filter(|q| q.len() >= 8);
    let asked: Vec<&Launched> = waiting.iter().filter(|l| quoted.as_ref().is_none_or(|q| squeeze(&l.command).contains(q.as_str()))).collect();
    let verdicts: Vec<Verdict> = asked.iter().map(|l| if l.tool == "Bash" { verify(&l.command, l.cwd.as_deref(), roots) } else { Verdict::Unknown }).collect();
    let nothing = UNSURE_PROMPT.is_match(&text) && !verdicts.is_empty() && verdicts.iter().all(|v| *v == Verdict::Nothing);
    nothing || (verdicts.contains(&Verdict::Inside) && !verdicts.contains(&Verdict::Unknown))
}

/// True only when every command the question can be about deletes nothing outside the session's own folders.
pub fn only_own_files(conversation: &str, prompt: &str) -> bool {
    asks_about_a_removal(prompt) && unfinished(conversation).is_some_and(|w| all_inside(prompt, &w, &roots_of(conversation)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Place {
        dir: PathBuf,
        roots: Roots,
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn place(name: &str) -> Place {
        let dir = std::env::temp_dir().join(format!("tower-removals-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["scratch/wt", "scratch/sub", "repo/pruebas/ABC-12/shots", "repo/pruebas/KEEP", "repo/src"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        let dir = std::fs::canonicalize(&dir).unwrap();
        std::os::unix::fs::symlink(dir.join("repo"), dir.join("scratch/link")).unwrap();
        let roots = Roots { scratch: Some(dir.join("scratch")), tests: Some(dir.join("repo/pruebas")), key: Some(re(r"\b(?:ABC)-\d+\b")) };
        Place { dir, roots }
    }

    impl Place {
        fn of(&self, command: &str) -> Verdict {
            let c = command.replace("@S", &self.dir.join("scratch").to_string_lossy()).replace("@R", &self.dir.join("repo").to_string_lossy());
            verify(&c, Some(&self.dir.join("repo").to_string_lossy()), &self.roots)
        }
    }

    #[test]
    fn deleting_only_in_the_sessions_own_folders_is_recognised() {
        let p = place("inside");
        for c in [
            "rm -f @S/a.png",
            "S=@S; rm -f $S/{m,d,f}[0-9].png $S/rt_*.json $S/q.php; date; rg -n \"\\.caption\" -B6 a.vue | tail -20; cd @R; git log -1 --format=%h -S'over' -- b.vue",
            "S=@S; rm -rf \"${S:?}\"/sub \"$S/wt\"/*",
            "cd @R/src; S=@S\nrm -f $S/wt/.env; git worktree remove --force $S/wt; git worktree list | grep -c scratch\n(cd ../x && php artisan tinker --execute='echo DB::table(\"t\")->delete();' </dev/null | tail -1)\nrm -f $S/{tok,ask.py,q1.json}; ls $S\ncd ..; bash scripts/jira.sh ABC-1 | sed -n 3,4p",
            "S=@S; cat > $S/del.php <<'EOF'\n$h=DB::selectOne(\"select 1\")->h; // it's $(fine)\nEOF\nphp $S/del.php 2>&1 | tail -3; rm -f $S/del.php $S/*.log.old 2>/dev/null",
            "cd @S && S=@S && rm -f $S/a b.txt ./c.txt",
            "cd @S; rm -f *.png",
            "rm -rf pruebas/ABC-12",
            "rm -rf @R/pruebas/ABC-12/shots/*.png && echo ok",
            "S=@S; if [ -f $S/a ]; then rm -f $S/a; fi; for i in 1 2; do sleep 1; done",
            "S=@S; echo one; S=@S; rm -f $S/a",
            "cd @S && rm -rf {sub,wt} [a-c].txt",
            "x=$(ls @S | head -1); echo \"$x\"; rm -f @S/a # done",
        ] {
            let expected = if c.ends_with("# done") { Verdict::Unknown } else { Verdict::Inside };
            assert_eq!(p.of(c), expected, "{c}");
        }
    }

    #[test]
    fn anything_outside_or_that_cannot_be_read_with_certainty_is_left_to_the_person() {
        let p = place("outside");
        for c in [
            "rm -rf @R/src",
            "rm -rf @S",
            "rm -rf @S/",
            "rm -rf @S/../repo/src",
            "rm -rf @S/link/src",
            "rm -rf @S/link/",
            "rm -rf @S/*/src",
            "rm -rf @S/*/",
            "rm -rf @S/.*",
            "rm -rf @S/{a,../../repo}",
            "rm -rf @S/{a,b/../../../repo}",
            "rm -rf @S/a /etc/x",
            "rm -rf $S/a",
            "rm -rf $HOME/a",
            "rm -rf ~/a",
            "false && S=@S; rm -rf $S/*",
            "cd /nope && S=@S; rm -rf $S/*",
            "true || S=@S && rm -rf $S/*",
            "S=@S | cat; rm -rf $S/*",
            "S=@S & rm -rf $S/*",
            "(S=@S); rm -rf $S/*",
            "S=@S true; rm -rf $S/*",
            "S=@S; S=/etc; rm -rf $S/a",
            "S=@S; unset S; rm -rf $S/a",
            "S=@S; read S; rm -rf $S/a",
            "S=@S; for S in /etc; do rm -rf $S/a; done",
            "S=@S; export S=/etc; rm -rf $S/a",
            "S=@S; eval 'S=/etc'; rm -rf $S/a",
            "S=@S; . ./env.sh; rm -rf $S/a",
            "S=@S; f(){ rm -rf /etc/x; }; f; rm -f $S/a",
            "S=@S; rm -f $S/$(cat name)",
            "S=@S; rm -f $S/$X",
            "S=@S; rm -f $S[1]/a",
            "IFS=/; S=@S; rm -rf $S/*",
            "S='@S /etc'; rm -rf $S/a",
            "cd /nope; rm -f *.png",
            "cd @S || true; rm -rf a; cd /nope || rm -rf b",
            "(cd @S && true); rm -rf src",
            "rm -f src/a.js",
            "rm -rf pruebas/KEEP",
            "rm -rf pruebas",
            "rm -rf pruebas/*",
            "rm -rf {/etc,a}",
            "rm -rf *",
            "cd @S && cd .. && rm -rf *",
            "rm -rf pruebas/ABC-12-old",
            "rm -f @S/a; find . -name x -delete",
            "rm -f @S/a; ls | xargs rm",
            "rm -f @S/a; find . -exec rm {} +",
            "rm -f @S/a; bash -c 'x'",
            "rm -f @S/a; echo x | sh",
            "rm -f @S/a; python3 -c 'import shutil; shutil.rmtree(\"/x\")'",
            "rm -f @S/a; python3 - <<'E'\nimport os; os.remove('/x')\nE",
            "rm -f @S/a; ssh h 'rm -rf /x'",
            "rm -f @S/a; git clean -fd",
            "rm -f @S/a; git rm x",
            "rm -f @S/a; git worktree remove @R/src",
            "git -C /x worktree remove @S/wt",
            "rm -f @S/a; $CMD x",
            "ln -s @R @S/new; rm -rf @S/wt/a",
            "mv @R/src @S/src; rm -rf @S/src",
            "echo \"<<EOF\"\nrm -rf /etc\nEOF",
            "cat <<EOF > a\n$(rm -rf /etc)\nEOF\nrm -f @S/a",
            "cat <<EOF\n EOF\nEOF\nrm -rf /etc",
            "rm -f @S/a `rm -rf /etc`",
            "rm -f @S/a \"$(rm -rf /etc)\"",
            "rm -f @S/a.png(N)",
            "rm -f @S/a # /etc/x",
            "rm -f @S/'a",
            "sudo rm -f @S/a",
            "rm --no-preserve-root -rf @S/a",
            "alias rm=x; rm -f @S/a",
        ] {
            assert_eq!(p.of(c), Verdict::Unknown, "{c}");
        }
    }

    #[test]
    fn a_command_that_only_reads_is_told_from_one_that_runs_other_things() {
        let p = place("reads");
        for c in [
            "ls -la",
            "F=$(grep -rl x app | head -3); for f in ${(f)F}; do grep -n y $f; done",
            "cd @R/src; git status --short | head -80; cat a.ts b.ts; F=$(grep -rlE 'x' components); echo \"$F\"; for f in ${(f)F}; do echo \"=== $f\"; grep -nE \"a|@remove\" \"$f\"; done",
            "cat a; f=$(git grep -l \"m\" -- g | head -3); for x in ${(f)f}; do echo \"== $x\"; grep -n -B12 \"m\" $x | head -40; done; git log --oneline -3 -- c",
            "grep x a | head; for f in ${(f)F}; do grep -nE 'trim' $f; done; sed -n 55,110p a.php 2>/dev/null",
            "lsof -nP | awk '{print $1,$9}' | sort -u | uniq -c > @S/out.txt",
            "if [ -f a ]; then find . -name '*.vue'; fi",
        ] {
            assert_eq!(p.of(c), Verdict::Nothing, "{c}");
        }
        for c in [
            "bash scripts/x.sh",
            "python3 a.py",
            "npm run clean",
            "./tool",
            "php artisan tinker --execute='x'",
            "echo x > a.txt",
            "PATH=/x; ls",
            "X=1 ls",
            "sed -i '' 's/a/b/' f",
            "sed -n 'w out' f",
            "sort -o f f",
            "uniq a b",
            "awk 'BEGIN{system(\"x\")}'",
            "find . -fprint x",
            "git branch -D x",
            "git -c alias.x=y log",
            "git diff --output=a",
            "rg --pre ./x y",
            "ls | xargs ./x",
            "/opt/ls",
            "mysql -e 'drop table x'",
        ] {
            assert_eq!(p.of(c), Verdict::Runs, "{c}");
        }
        for c in ["echo ${(e)F}", "echo ${~F}", "for f in ${(f)F}; do rm $f; done"] {
            assert_eq!(p.of(c), Verdict::Unknown, "{c}");
        }
    }

    fn launched(command: &str) -> Launched {
        Launched { conversation: "c".into(), id: "t".into(), tool: "Bash".into(), command: command.into(), cwd: None, at: 0 }
    }

    const UNSURE: &str = "Claude Code can't be sure it read this command the way the shell will, so it can't rule out a dangerous removal. Read the command. Do you want to proceed?";

    #[test]
    fn only_the_two_questions_about_removals_count() {
        assert!(asks_about_a_removal(UNSURE));
        assert!(asks_about_a_removal("Dangerous rm operation on possibly-empty variable path: $S/a in `rm $S/a` (rewrite it"));
        assert!(!asks_about_a_removal("Bash command rm -rf x Do you want to proceed?"));
        assert!(!asks_about_a_removal("Do you want to make this edit to a.js?"));
    }

    #[test]
    fn every_command_the_question_can_be_about_has_to_pass() {
        let p = place("asked");
        let s = p.dir.join("scratch").to_string_lossy().to_string();
        let good = launched(&format!("S={s}; rm -f $S/*.png"));
        let bad = launched("rm -rf $X/a");
        let reading = launched("ls");
        assert!(all_inside(UNSURE, &[good.clone(), reading.clone()], &p.roots));
        assert!(!all_inside(UNSURE, &[good.clone(), bad.clone()], &p.roots));
        assert!(all_inside(UNSURE, &[reading.clone()], &p.roots));
        assert!(!all_inside(UNSURE, &[reading.clone(), launched("bash x.sh")], &p.roots));
        assert!(!all_inside(UNSURE, &[reading.clone(), bad.clone()], &p.roots));
        assert!(all_inside(UNSURE, &[good.clone(), launched("bash x.sh")], &p.roots));
        assert!(!all_inside("Dangerous rm operation on possibly-empty variable path: x", &[reading], &p.roots));
        assert!(!all_inside(UNSURE, &[], &p.roots));
        let named = "Dangerous rm operation on possibly-empty variable path: $S/*.png in `rm -f\n $S/*.p…` (rewrite it as x)";
        assert!(all_inside(named, &[good.clone(), bad], &p.roots));
        assert!(!all_inside(&named.replace("$S/*.p…", "$X/a"), &[good], &p.roots));
    }

    #[test]
    fn a_command_with_a_result_is_no_longer_waiting() {
        let now = "2026-01-01T10:00:00.000Z";
        let run = |id: &str| json!({ "timestamp": now, "cwd": "/w", "message": { "content": [{ "type": "tool_use", "id": id, "name": "Bash", "input": { "command": "ls" } }] } }).to_string();
        let end = json!({ "timestamp": now, "message": { "content": [{ "type": "tool_result", "tool_use_id": "a", "content": "x" }] } }).to_string();
        let (mut l, mut f) = (Vec::new(), HashSet::new());
        read_transcript(&format!("{}\n{}\n{end}\n", run("a"), run("b")), "c", 0, &mut l, &mut f);
        l.retain(|x| !f.contains(&x.id));
        assert_eq!(l.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["b"]);
        assert_eq!(l[0].cwd.as_deref(), Some("/w"));
    }

    #[test]
    fn the_scratch_folder_belongs_to_one_conversation() {
        assert_eq!(scratch_name("11111111-2222-4333-8444-000000000901"), "347540203176");
    }
}
