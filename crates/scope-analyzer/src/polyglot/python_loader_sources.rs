use super::{
    python_expression_locals::{ExpressionLocals, Lookup},
    python_lexer::Token,
    python_loader_scopes::{Frame, Kind},
    python_loader_values::{Callee, Loader, Value, merge},
    python_loaders::{Tracker, state},
    python_sequences::unparenthesized,
};
use std::{collections::HashSet, ops::Range};

pub(crate) const ALIAS_DEPTH: usize = 8;
const SCANNED_SOURCES: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Source<'a> {
    scope: usize,
    reference: Callee<'a>,
    opaque: bool,
}

impl<'a> Source<'a> {
    pub(crate) fn module(name: &'a str) -> Self {
        Self {
            scope: 0,
            reference: Callee::Name(name),
            opaque: false,
        }
    }

    fn through(self, reference: Callee<'a>, opaque: bool) -> Option<Self> {
        let reference = match (self.reference, reference) {
            (found, Callee::Name(_)) => found,
            (Callee::Name(binding), Callee::Attribute(_, member)) => {
                Callee::Attribute(binding, member)
            }
            (Callee::Attribute(..), Callee::Attribute(..)) => return None,
        };
        Some(Self {
            reference,
            opaque: self.opaque || opaque,
            ..self
        })
    }

    pub(crate) fn opaque(self) -> Self {
        Self {
            opaque: true,
            ..self
        }
    }

    pub(crate) fn scope(self) -> usize {
        self.scope
    }

    pub(crate) fn binding(self) -> &'a str {
        self.reference.binding()
    }

    pub(crate) fn value(
        self,
        receiver: Option<Value<'a>>,
        state: impl Fn(Loader) -> Value<'a>,
    ) -> Option<Value<'a>> {
        let found = self.reference.called(receiver, state)?;
        Some(match (self.opaque, found.may_load()) {
            (false, _) => found,
            (true, true) => Value::Uncertain,
            (true, false) => Value::Unrelated,
        })
    }
}

pub(crate) fn join<'a>(
    mut sources: Vec<Source<'a>>,
    more: impl IntoIterator<Item = Source<'a>>,
) -> Vec<Source<'a>> {
    let mut known = HashSet::new();
    for (index, source) in more.into_iter().enumerate() {
        let new = if index < SCANNED_SOURCES {
            !sources.contains(&source)
        } else {
            if known.is_empty() {
                known.extend(sources.iter().copied());
            }
            known.insert(source)
        };
        if new {
            sources.push(source);
        }
    }
    sources
}

#[derive(Clone)]
pub(crate) struct DeferredCall<'t, 'a> {
    source: Source<'a>,
    pub(crate) reported: Callee<'a>,
    receiver: Option<Value<'a>>,
    pub(crate) value: Option<Value<'a>>,
    pub(crate) call: &'t [Token<'a>],
}

impl<'a> DeferredCall<'_, 'a> {
    pub(crate) fn scope(&self) -> usize {
        self.source.scope
    }

    pub(crate) fn binding(&self) -> &'a str {
        self.source.binding()
    }

    pub(crate) fn called(
        &self,
        receiver: Option<Value<'a>>,
        state: impl Fn(Loader) -> Value<'a>,
    ) -> Option<Value<'a>> {
        let found = self.source.value(receiver, &state)?;
        self.reported.called(Some(found), state)
    }
}

fn exact(tokens: &[Token<'_>]) -> bool {
    matches!(
        unparenthesized(tokens),
        [Token::Name(_)] | [Token::Name(_), Token::Dot, Token::Name(_)]
    )
}

impl<'t, 'a> Tracker<'t, 'a> {
    pub(crate) fn sources(&self, value: &[Token<'a>]) -> Vec<Source<'a>> {
        let locals = ExpressionLocals::new(value);
        self.range_sources(
            value,
            &locals,
            0..value.len(),
            false,
            0,
            &mut HashSet::new(),
        )
    }

    pub(crate) fn supplied_sources(&self, value: &[Token<'a>]) -> Vec<Source<'a>> {
        let locals = ExpressionLocals::new(value);
        self.range_sources(value, &locals, 0..value.len(), true, 0, &mut HashSet::new())
    }

    pub(crate) fn range_sources(
        &self,
        tokens: &[Token<'a>],
        locals: &ExpressionLocals<'a>,
        range: Range<usize>,
        opaque: bool,
        depth: usize,
        followed: &mut HashSet<(Range<usize>, bool, usize)>,
    ) -> Vec<Source<'a>> {
        let opaque = opaque || !exact(&tokens[range.clone()]);
        let mut found = Vec::new();
        if depth > ALIAS_DEPTH {
            return found;
        }
        let enclosed = locals.deferred(range.start);
        for index in range {
            let Token::Name(name) = tokens[index] else {
                continue;
            };
            if name.starts_with(|first: char| first.is_ascii_digit())
                || index > 0 && tokens[index - 1] == Token::Dot
                || locals.declares(index)
                || locals.deferred(index) && !enclosed
            {
                continue;
            }
            if locals.shadows(index, name) {
                for source in locals.sources(index, name) {
                    if followed.insert((source.clone(), opaque, depth)) {
                        let inner =
                            self.range_sources(tokens, locals, source, opaque, depth + 1, followed);
                        found = join(found, inner);
                    }
                }
                continue;
            }
            let reference = match tokens.get(index + 1..index + 3) {
                Some([Token::Dot, Token::Name(member)]) => Callee::Attribute(name, member),
                _ => Callee::Name(name),
            };
            found = join(
                found,
                self.reference_sources(reference, locals.lookup(index), opaque),
            );
        }
        found
    }

    pub(crate) fn reference_sources(
        &self,
        reference: Callee<'a>,
        lookup: Lookup,
        opaque: bool,
    ) -> Vec<Source<'a>> {
        let (index, crossed) = self.find(reference.binding(), lookup);
        let Some(index) = index else {
            return crossed
                .then_some(Source {
                    scope: 0,
                    reference,
                    opaque,
                })
                .into_iter()
                .collect();
        };
        let direct = crossed.then_some(Source {
            scope: self.scope_of(index),
            reference,
            opaque,
        });
        let inherited = self.frames[index]
            .sources
            .get(reference.binding())
            .into_iter()
            .flatten()
            .filter_map(|source| source.through(reference, opaque));
        join(direct.into_iter().collect(), inherited)
    }

    pub(crate) fn local_sources(&self, name: &str) -> Vec<Source<'a>> {
        for frame in self.frames.iter().rev() {
            if frame.bindings.contains_key(name) {
                return frame.sources.get(name).cloned().unwrap_or_default();
            }
            if frame.kind != Kind::Branch {
                break;
            }
        }
        Vec::new()
    }

    pub(crate) fn shadowed_call(
        &mut self,
        tokens: &[Token<'a>],
        locals: &ExpressionLocals<'a>,
        (callee, index): (Callee<'a>, usize),
        call: &'t [Token<'a>],
    ) {
        let ranges = locals.sources(index, callee.binding()).collect::<Vec<_>>();
        if ranges
            .iter()
            .any(|range| self.references_loader(&tokens[range.clone()]))
        {
            return self.uncertain(callee);
        }
        let mut followed = HashSet::new();
        let sources = ranges.into_iter().fold(Vec::new(), |found, range| {
            let inner = self.range_sources(tokens, locals, range, false, 1, &mut followed);
            join(found, inner)
        });
        for source in sources {
            self.defer(source, callee, Some(Value::Unrelated), call);
        }
    }

    pub(crate) fn defer(
        &mut self,
        source: Source<'a>,
        reported: Callee<'a>,
        value: Option<Value<'a>>,
        call: &'t [Token<'a>],
    ) {
        let mut deferred = DeferredCall {
            source,
            reported,
            receiver: self.scoped(source.scope, source.binding()),
            value,
            call,
        };
        self.escaped_writes(&mut deferred);
        self.deferred.push(deferred);
    }

    pub(crate) fn scoped(&self, scope: usize, name: &str) -> Option<Value<'a>> {
        self.frames[self.region(scope)]
            .iter()
            .rev()
            .find_map(|frame| frame.bindings.get(name).copied())
    }

    pub(crate) fn observe_name(&mut self, scope: usize, name: &str, value: Value<'a>) {
        let frames = &self.frames;
        for call in &mut self.deferred {
            if call.scope() == scope && call.binding() == name {
                call.receiver = Some(value);
                let current = call.called(call.receiver, |loader| state(frames, loader));
                call.value = merge(call.value, current);
            }
        }
        self.follow_links(|source| source.scope == scope && source.binding() == name);
    }

    pub(crate) fn observe_attribute(&mut self) {
        let frames = &self.frames;
        for call in &mut self.deferred {
            let current = call.called(call.receiver, |loader| state(frames, loader));
            call.value = merge(call.value, current);
        }
        self.follow_links(|_| true);
    }

    fn escaped_writes(&self, call: &mut DeferredCall<'t, 'a>) {
        for (index, frame) in self.frames.iter().enumerate() {
            for (name, value) in &frame.escaped {
                let current = match Loader::attribute_named(name) {
                    Some(loader) => call.called(call.receiver, |found| {
                        if found == loader {
                            *value
                        } else {
                            self.state(found)
                        }
                    }),
                    None if index == call.scope() && *name == call.binding() => {
                        call.called(Some(*value), |loader| self.state(loader))
                    }
                    None => None,
                };
                call.value = merge(call.value, current);
            }
        }
    }

    pub(crate) fn retire(&mut self, scope: usize, popped: &Frame<'a>) {
        let mut escaped = Vec::new();
        for (index, frame) in self.frames.iter_mut().enumerate() {
            for (name, sources) in &mut frame.sources {
                let (retired, kept) = sources
                    .drain(..)
                    .partition::<Vec<_>, _>(|source| source.scope >= scope);
                *sources = kept;
                escaped.extend(retired.into_iter().map(|source| (index, *name, source)));
            }
            frame.sources.retain(|_, sources| !sources.is_empty());
            frame.subject_sources.retain(|source| source.scope < scope);
        }
        let settled = escaped
            .into_iter()
            .filter_map(|(index, name, source)| {
                let receiver = popped.bindings.get(source.binding()).copied();
                let value = source.value(receiver, |loader| {
                    popped
                        .bindings
                        .get(loader.attribute())
                        .copied()
                        .unwrap_or_else(|| self.state(loader))
                })?;
                Some((index, name, value))
            })
            .collect::<Vec<_>>();
        for (index, name, value) in settled {
            let previous = self.frames[index].bindings.get(name).copied();
            let merged = merge(previous, Some(value)).unwrap_or(value);
            if previous != Some(merged) {
                self.frames[index].bindings.insert(name, merged);
                self.wrote(name);
                self.observe_name(self.scope_of(index), name, merged);
            }
        }
    }
}
