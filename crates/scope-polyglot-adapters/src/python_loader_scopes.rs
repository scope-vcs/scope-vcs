use crate::{
    python_loader_sources::Source,
    python_loader_values::{Value, merge},
    python_loaders::Tracker,
};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Module,
    Function,
    Class,
    Branch,
}

#[derive(Clone)]
pub(crate) struct Frame<'a> {
    pub(crate) indent: usize,
    pub(crate) kind: Kind,
    pub(crate) owner: Kind,
    pub(crate) bindings: BTreeMap<&'a str, Value<'a>>,
    pub(crate) sources: BTreeMap<&'a str, Vec<Source<'a>>>,
    pub(crate) declared: BTreeMap<&'a str, Kind>,
    pub(crate) cleared: Vec<&'a str>,
    pub(crate) escaped: Vec<(&'a str, Value<'a>)>,
    pub(crate) subject: Value<'a>,
    pub(crate) subject_sources: Vec<Source<'a>>,
}

impl<'a> Frame<'a> {
    pub(crate) fn new(indent: usize, kind: Kind, owner: Kind) -> Self {
        Self {
            indent,
            kind,
            owner,
            bindings: BTreeMap::new(),
            sources: BTreeMap::new(),
            declared: BTreeMap::new(),
            cleared: Vec::new(),
            escaped: Vec::new(),
            subject: Value::Unrelated,
            subject_sources: Vec::new(),
        }
    }
}

impl<'a> Tracker<'_, 'a> {
    pub(crate) fn bind(&mut self, name: &'a str, value: Value<'a>) {
        self.bind_sourced(name, value, Vec::new());
    }

    pub(crate) fn bind_sourced(
        &mut self,
        name: &'a str,
        value: Value<'a>,
        sources: Vec<Source<'a>>,
    ) {
        if let Some(index) = self.declared_owner(name) {
            let frame = &mut self.frames[index];
            let previous = frame
                .bindings
                .get(name)
                .copied()
                .unwrap_or(Value::Unrelated);
            let merged = merge(Some(previous), Some(value)).unwrap_or(value);
            frame.bindings.insert(name, merged);
            let scope = self.scope_of(index);
            self.frames[scope].escaped.push((name, value));
            return self.observe_name(scope, name, merged);
        }
        if let Some(frame) = self.frames.last_mut() {
            frame.bindings.insert(name, value);
            if sources.is_empty() {
                frame.sources.remove(name);
            } else {
                frame.sources.insert(name, sources);
            }
            let scope = self.scope_of(self.frames.len() - 1);
            self.observe_name(scope, name, value);
        }
    }

    pub(crate) fn scope_of(&self, index: usize) -> usize {
        self.frames[..=index]
            .iter()
            .rposition(|frame| frame.kind != Kind::Branch)
            .unwrap_or(0)
    }

    pub(crate) fn declare(&mut self, name: &'a str, owner: Kind) {
        if let Some(frame) = self
            .frames
            .iter_mut()
            .rev()
            .find(|frame| frame.kind != Kind::Branch)
            .filter(|frame| frame.kind != Kind::Module)
        {
            frame.declared.insert(name, owner);
        }
    }

    fn declared_owner(&self, name: &str) -> Option<usize> {
        let scope = self
            .frames
            .iter()
            .rposition(|frame| frame.kind != Kind::Branch)?;
        let owner = *self.frames[scope].declared.get(name)?;
        let enclosing = &self.frames[..scope];
        enclosing
            .iter()
            .rposition(|frame| frame.owner == owner && frame.bindings.contains_key(name))
            .or_else(|| enclosing.iter().rposition(|frame| frame.kind == owner))
    }

    pub(crate) fn push(&mut self, indent: usize, kind: Kind) {
        let owner = match kind {
            Kind::Branch => self.frames.last().map_or(Kind::Module, |frame| frame.owner),
            kind @ (Kind::Module | Kind::Function | Kind::Class) => kind,
        };
        self.frames.push(Frame::new(indent, kind, owner));
    }

    pub(crate) fn local(&self, name: &str) -> Option<Value<'a>> {
        for frame in self.frames.iter().rev() {
            if let Some(value) = frame.bindings.get(name) {
                return Some(*value);
            }
            if frame.kind != Kind::Branch {
                break;
            }
        }
        None
    }

    pub(crate) fn resolve(&self, name: &str) -> (Option<Value<'a>>, Option<usize>) {
        self.resolve_from(name, false)
    }

    pub(crate) fn resolve_from(
        &self,
        name: &str,
        crossed: bool,
    ) -> (Option<Value<'a>>, Option<usize>) {
        let (index, crossed) = self.find(name, crossed);
        let scope = index.map_or(0, |index| self.scope_of(index));
        let value = index.and_then(|index| self.frames[index].bindings.get(name).copied());
        (value, crossed.then_some(scope))
    }

    pub(crate) fn find(&self, name: &str, mut crossed: bool) -> (Option<usize>, bool) {
        for (index, frame) in self.frames.iter().enumerate().rev() {
            if crossed && frame.owner == Kind::Class {
                continue;
            }
            if frame.bindings.contains_key(name) {
                return (Some(index), crossed);
            }
            crossed |= frame.kind == Kind::Function;
            if frame.kind != Kind::Branch && frame.declared.get(name) == Some(&Kind::Module) {
                let global = self.frames.iter().rposition(|frame| {
                    frame.owner == Kind::Module && frame.bindings.contains_key(name)
                });
                return (global, crossed);
            }
        }
        (None, crossed)
    }
}
