use crate::{
    python_exports::{Block, compound_header},
    python_lexer::Token,
    python_loader_scopes::{Frame, Kind},
    python_loader_sources::Source,
    python_loader_values::Value,
    python_loaders::Tracker,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

const LOOP_PASSES: usize = 4;
const DRY_RUN_STEPS: usize = 512;

pub(crate) type Line<'t, 'a> = (usize, &'t [Token<'a>]);
pub(crate) type Bindings<'a> = Vec<(
    BTreeMap<&'a str, Value<'a>>,
    BTreeMap<&'a str, Vec<Source<'a>>>,
)>;
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Run,
    Converge,
    Widen,
}

pub(crate) struct LoopWork<'a> {
    mode: Mode,
    remaining: usize,
    writes: BTreeSet<&'a str>,
}

impl LoopWork<'_> {
    pub(crate) fn new() -> Self {
        Self {
            mode: Mode::Run,
            remaining: DRY_RUN_STEPS,
            writes: BTreeSet::new(),
        }
    }
}

pub(crate) type Declarations<'a> = BTreeMap<usize, Vec<(&'a str, Kind)>>;

pub(crate) fn logical_lines<'t, 'a>(tokens: &'t [Token<'a>]) -> Vec<Line<'t, 'a>> {
    tokens
        .split(|token| *token == Token::Newline)
        .map(|line| match line {
            [Token::Indent(width), rest @ ..] => (*width, rest),
            line => (0, line),
        })
        .filter(|(_, line)| !line.is_empty())
        .collect()
}

pub(crate) fn scope_declarations<'a>(lines: &[Line<'_, 'a>]) -> Declarations<'a> {
    lines
        .iter()
        .enumerate()
        .filter_map(|(index, (width, line))| {
            let (Block::Scope, colon) = compound_header(line)? else {
                return None;
            };
            let mut names = declared_names(&line[colon + 1..]);
            let mut nested = None;
            for (inner, line) in lines[index + 1..]
                .iter()
                .take_while(|(inner, _)| inner > width)
            {
                if nested.is_some_and(|nested| inner > nested) {
                    continue;
                }
                nested = None;
                match compound_header(line) {
                    Some((Block::Scope, _)) => nested = Some(inner),
                    Some((Block::Branch, colon)) => {
                        names.extend(declared_names(&line[colon + 1..]))
                    }
                    None => names.extend(declared_names(line)),
                }
            }
            (!names.is_empty()).then_some((index, names))
        })
        .collect()
}

fn declared_names<'a>(line: &[Token<'a>]) -> Vec<(&'a str, Kind)> {
    line.split(|token| *token == Token::Semicolon)
        .flat_map(|statement| {
            let owner = match statement.first() {
                Some(Token::Name("global")) => Some(Kind::Module),
                Some(Token::Name("nonlocal")) => Some(Kind::Function),
                _ => None,
            };
            statement
                .iter()
                .skip(1)
                .filter_map(move |token| Some((token.name()?, owner?)))
        })
        .collect()
}

fn is_loop(line: &[Token<'_>]) -> bool {
    matches!(
        line,
        [Token::Name("for" | "while"), ..] | [Token::Name("async"), Token::Name("for"), ..]
    )
}

fn bindings<'a>(frames: &[Frame<'a>]) -> Bindings<'a> {
    frames
        .iter()
        .map(|frame| (frame.bindings.clone(), frame.sources.clone()))
        .collect()
}

fn widen<'a>(entry: Bindings<'a>, exit: Bindings<'a>) -> Bindings<'a> {
    entry
        .into_iter()
        .zip(exit)
        .map(|((entry, _), (mut exit, sources))| {
            for (name, value) in &mut exit {
                if entry.get(name) != Some(value) {
                    *value = Value::Uncertain;
                }
            }
            (exit, sources)
        })
        .collect()
}

fn settled(entry: &Bindings<'_>, exit: &Bindings<'_>) -> bool {
    let loads = |name: &str| {
        entry
            .iter()
            .any(|(bindings, _)| bindings.get(name).is_some_and(|value| value.may_load()))
    };
    entry.len() == exit.len()
        && entry
            .iter()
            .zip(exit)
            .all(|((before, sources), (after, written))| {
                sources == written
                    && before.keys().all(|name| after.contains_key(name))
                    && after.iter().all(|(name, value)| match before.get(name) {
                        Some(previous) => previous == value,
                        None => *value == Value::Unrelated && !loads(name),
                    })
            })
}

impl<'t, 'a> Tracker<'t, 'a> {
    pub(crate) fn run(&mut self, lines: Range<usize>) {
        let mut index = lines.start;
        while index < lines.end {
            if self.work.mode == Mode::Converge {
                if self.work.remaining == 0 {
                    return;
                }
                self.work.remaining -= 1;
            }
            index = self.step(index);
        }
    }

    fn step(&mut self, index: usize) -> usize {
        let (width, line) = self.lines[index];
        while self.frames.len() > 1
            && self
                .frames
                .last()
                .is_some_and(|frame| frame.indent >= width)
        {
            self.pop();
        }
        if compound_header(line).is_none() {
            self.statements(line);
            return index + 1;
        }
        if is_loop(line) {
            let end = (index + 1..self.lines.len())
                .find(|line| self.lines[*line].0 <= width)
                .unwrap_or(self.lines.len());
            match self.work.mode {
                Mode::Run => self.converge(index..end),
                Mode::Converge => {
                    self.iterate(index..end);
                    return end;
                }
                Mode::Widen => {}
            }
        }
        self.enter(index);
        index + 1
    }

    fn enter(&mut self, index: usize) {
        let (width, line) = self.lines[index];
        let Some((_, colon)) = compound_header(line) else {
            return;
        };
        self.header(width, &line[..colon]);
        for (name, owner) in self.declarations.get(&index).cloned().unwrap_or_default() {
            self.declare(name, owner);
        }
        if let Some(names) = self.function_locals.get(&index).cloned() {
            self.predeclare(&names);
        }
        self.statements(&line[colon + 1..]);
    }

    fn iterate(&mut self, lines: Range<usize>) {
        let depth = self.frames.len();
        for pass in 1..=LOOP_PASSES {
            let entry = bindings(&self.frames);
            self.enter(lines.start);
            self.run(lines.start + 1..lines.end);
            while self.frames.len() > depth {
                self.pop();
            }
            let exit = bindings(&self.frames);
            if self.work.remaining == 0 || settled(&entry, &exit) {
                return;
            }
            if pass == LOOP_PASSES {
                self.loop_entry = Some(widen(entry, exit));
                self.enter_loop();
            }
        }
    }

    fn converge(&mut self, lines: Range<usize>) {
        if !self.may_rebind(lines.clone()) {
            return;
        }
        let entry = match self.work.remaining {
            0 => None,
            _ => self.fixed_point(lines.clone()),
        };
        let entry = entry.unwrap_or_else(|| self.widened(lines));
        self.loop_entry = Some(entry);
    }

    fn fixed_point(&mut self, lines: Range<usize>) -> Option<Bindings<'a>> {
        let mut entry = bindings(&self.frames);
        for pass in 1..=LOOP_PASSES {
            let exit = self.dry_pass(Mode::Converge, lines.clone(), entry.clone());
            if self.work.remaining == 0 {
                return None;
            }
            if settled(&entry, &exit) {
                break;
            }
            entry = if pass == LOOP_PASSES {
                widen(entry, exit)
            } else {
                exit
            };
        }
        Some(entry)
    }

    fn widened(&mut self, lines: Range<usize>) -> Bindings<'a> {
        let entry = bindings(&self.frames);
        self.work.writes.clear();
        let mut exit = self.dry_pass(Mode::Widen, lines, entry.clone());
        let writes = std::mem::take(&mut self.work.writes);
        if settled(&entry, &exit) {
            return entry;
        }
        for (bindings, _) in &mut exit {
            for (name, value) in bindings.iter_mut() {
                if writes.contains(name) {
                    *value = Value::Uncertain;
                }
            }
        }
        exit
    }

    fn dry_pass(&mut self, mode: Mode, lines: Range<usize>, entry: Bindings<'a>) -> Bindings<'a> {
        let frames = self.frames.clone();
        let deferred = self.deferred.clone();
        let links = self.links.clone();
        let emitted = self.requests.len();
        let previous = std::mem::replace(&mut self.work.mode, mode);
        self.loop_entry = Some(entry);
        self.enter(lines.start);
        self.run(lines.start + 1..lines.end);
        while self.frames.len() > frames.len() {
            self.pop();
        }
        self.work.mode = previous;
        let exit = bindings(&self.frames);
        self.frames = frames;
        self.deferred = deferred;
        self.links = links;
        self.requests.truncate(emitted);
        exit
    }

    pub(crate) fn wrote(&mut self, name: &'a str) {
        if self.work.mode == Mode::Widen {
            self.work.writes.insert(name);
        }
    }

    fn may_rebind(&self, lines: Range<usize>) -> bool {
        self.lines[lines]
            .iter()
            .flat_map(|(_, line)| line.iter())
            .filter_map(|token| token.name())
            .any(|name| {
                matches!(name, "import" | "from") || self.resolve(name).is_some_and(Value::may_load)
            })
    }

    pub(crate) fn enter_loop(&mut self) {
        if let Some(entry) = self.loop_entry.take() {
            for (frame, (bindings, sources)) in self.frames.iter_mut().zip(entry) {
                frame.bindings = bindings;
                frame.sources = sources;
            }
        }
    }
}
