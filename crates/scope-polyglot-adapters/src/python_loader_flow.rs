use crate::{
    python_exports::{Block, compound_header},
    python_lexer::Token,
    python_loader_scopes::{Frame, Kind},
    python_loader_sources::Source,
    python_loader_values::Value,
    python_loaders::Tracker,
};
use std::{collections::BTreeMap, ops::Range};

const LOOP_PASSES: usize = 4;

pub(crate) type Line<'t, 'a> = (usize, &'t [Token<'a>]);
pub(crate) type Bindings<'a> = Vec<(
    BTreeMap<&'a str, Value<'a>>,
    BTreeMap<&'a str, Vec<Source<'a>>>,
)>;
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

impl<'t, 'a> Tracker<'t, 'a> {
    pub(crate) fn run(&mut self, lines: Range<usize>) {
        for index in lines {
            self.step(index, true);
        }
    }

    fn step(&mut self, index: usize, converge: bool) {
        let (width, line) = self.lines[index];
        while self.frames.len() > 1
            && self
                .frames
                .last()
                .is_some_and(|frame| frame.indent >= width)
        {
            self.pop();
        }
        let Some((_, colon)) = compound_header(line) else {
            return self.statements(line);
        };
        if converge && is_loop(line) {
            self.converge(index, width);
        }
        self.header(width, &line[..colon]);
        for (name, owner) in self.declarations.get(&index).cloned().unwrap_or_default() {
            self.declare(name, owner);
        }
        self.statements(&line[colon + 1..]);
    }

    fn converge(&mut self, index: usize, width: usize) {
        let end = (index + 1..self.lines.len())
            .find(|line| self.lines[*line].0 <= width)
            .unwrap_or(self.lines.len());
        if !self.may_rebind(index..end) {
            return;
        }
        let frames = self.frames.clone();
        let deferred = self.deferred.clone();
        let links = self.links.clone();
        let emitted = self.requests.len();
        let mut entry = bindings(&frames);
        for pass in 1..=LOOP_PASSES {
            self.loop_entry = Some(entry.clone());
            self.step(index, false);
            self.run(index + 1..end);
            while self.frames.len() > frames.len() {
                self.pop();
            }
            let exit = bindings(&self.frames);
            self.frames = frames.clone();
            self.deferred = deferred.clone();
            self.links = links.clone();
            self.requests.truncate(emitted);
            if exit == entry {
                break;
            }
            entry = if pass == LOOP_PASSES {
                widen(entry, exit)
            } else {
                exit
            };
        }
        self.loop_entry = Some(entry);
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
