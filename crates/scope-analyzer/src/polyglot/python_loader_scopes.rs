use super::{
    python_expression_locals::Lookup,
    python_loader_sources::{Source, join},
    python_loader_values::{Value, merge},
    python_loaders::Tracker,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Link<'a> {
    pub(crate) scope: usize,
    name: &'a str,
    pub(crate) source: Source<'a>,
}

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
    pub(crate) locals: BTreeSet<&'a str>,
    pub(crate) cleared: Vec<&'a str>,
    pub(crate) escaped: Vec<(&'a str, Value<'a>)>,
    pub(crate) subject: Value<'a>,
    pub(crate) subject_sources: Vec<Source<'a>>,
    pub(crate) defines: Option<&'a str>,
}

impl<'a> Frame<'a> {
    fn owns(&self, name: &str) -> bool {
        self.bindings.contains_key(name) || self.kind != Kind::Class && self.locals.contains(name)
    }

    pub(crate) fn new(indent: usize, kind: Kind, owner: Kind) -> Self {
        Self {
            indent,
            kind,
            owner,
            bindings: BTreeMap::new(),
            sources: BTreeMap::new(),
            declared: BTreeMap::new(),
            locals: BTreeSet::new(),
            cleared: Vec::new(),
            escaped: Vec::new(),
            subject: Value::Unrelated,
            subject_sources: Vec::new(),
            defines: None,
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
        self.wrote(name);
        if let Some(index) = self.declared_owner(name) {
            let scope = self.scope_of(index);
            let frame = &mut self.frames[index];
            let previous = frame
                .bindings
                .get(name)
                .copied()
                .unwrap_or(Value::Unrelated);
            let merged = merge(Some(previous), Some(value)).unwrap_or(value);
            frame.bindings.insert(name, merged);
            let inherited = frame.sources.remove(name).unwrap_or_default();
            let joined = join(inherited, sources.iter().copied());
            if !joined.is_empty() {
                frame.sources.insert(name, joined);
            }
            let linked = self
                .links
                .iter()
                .filter(|link| link.scope == scope && link.name == name)
                .map(|link| link.source)
                .collect::<Vec<_>>();
            let known = linked.len();
            let new = join(linked, sources).into_iter().skip(known);
            self.links.extend(new.map(|source| Link {
                scope,
                name,
                source,
            }));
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

    pub(crate) fn follow_links(&mut self, followed: impl Fn(Source<'a>) -> bool) {
        let updates = self
            .links
            .iter()
            .filter(|link| followed(link.source))
            .filter_map(|link| {
                let receiver = self.scoped(link.source.scope(), link.source.binding());
                let value = link.source.value(receiver, |loader| self.state(loader))?;
                Some((link.scope, link.name, value))
            })
            .collect::<Vec<_>>();
        for (scope, name, value) in updates {
            let region = self.region(scope);
            let Some(frame) = self.frames[region]
                .iter_mut()
                .rev()
                .find(|frame| frame.bindings.contains_key(name))
            else {
                continue;
            };
            let previous = frame.bindings[name];
            let merged = merge(Some(previous), Some(value)).unwrap_or(value);
            if merged != previous {
                frame.bindings.insert(name, merged);
                self.wrote(name);
                self.observe_name(scope, name, merged);
            }
        }
    }

    pub(crate) fn region(&self, scope: usize) -> Range<usize> {
        let start = scope.min(self.frames.len());
        let end = self.frames[start..]
            .iter()
            .skip(1)
            .position(|frame| frame.kind != Kind::Branch)
            .map_or(self.frames.len(), |offset| start + 1 + offset);
        start..end
    }

    pub(crate) fn class_fallback(&self, name: &'a str) -> Option<(Value<'a>, Vec<Source<'a>>)> {
        let scope = self
            .frames
            .iter()
            .rposition(|frame| frame.kind != Kind::Branch)?;
        let class = &self.frames[scope];
        if class.kind != Kind::Class || class.declared.contains_key(name) {
            return None;
        }
        let deferred = self.frames[..scope]
            .iter()
            .any(|frame| frame.kind == Kind::Function)
            .then(|| Source::module(name))
            .into_iter()
            .collect();
        let Some(global) = self.global(name) else {
            return Some((Value::Unrelated, deferred));
        };
        let frame = &self.frames[global];
        let inherited = frame.sources.get(name).into_iter().flatten().copied();
        Some((frame.bindings[name], join(deferred, inherited)))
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
            .rposition(|frame| frame.owner == owner && frame.owns(name))
            .or_else(|| enclosing.iter().rposition(|frame| frame.kind == owner))
    }

    pub(crate) fn predeclare(&mut self, names: &BTreeSet<&'a str>) {
        if let Some(frame) = self.frames.last_mut() {
            frame.locals = names
                .iter()
                .filter(|name| !frame.declared.contains_key(*name))
                .copied()
                .collect();
        }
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

    pub(crate) fn resolve(&self, name: &str) -> Option<Value<'a>> {
        self.resolve_from(name, Lookup::default())
    }

    pub(crate) fn resolve_from(&self, name: &str, lookup: Lookup) -> Option<Value<'a>> {
        let (index, _) = self.find(name, lookup);
        index.and_then(|index| self.frames[index].bindings.get(name).copied())
    }

    fn global(&self, name: &str) -> Option<usize> {
        self.frames
            .iter()
            .rposition(|frame| frame.owner == Kind::Module && frame.bindings.contains_key(name))
    }

    pub(crate) fn find(&self, name: &str, lookup: Lookup) -> (Option<usize>, bool) {
        let Lookup {
            deferred: mut crossed,
            skips_classes: mut skipping,
        } = lookup;
        let mut nonlocal = false;
        for (index, frame) in self.frames.iter().enumerate().rev() {
            if skipping && frame.owner == Kind::Class || nonlocal && frame.owner != Kind::Function {
                continue;
            }
            if frame.owns(name) {
                return (Some(index), crossed);
            }
            if frame.kind == Kind::Class && frame.locals.contains(name) {
                let enclosed = self.frames[..index]
                    .iter()
                    .any(|frame| frame.kind == Kind::Function);
                return (self.global(name), crossed || enclosed);
            }
            crossed |= frame.kind == Kind::Function;
            skipping |= matches!(frame.kind, Kind::Function | Kind::Class);
            match frame
                .declared
                .get(name)
                .filter(|_| frame.kind != Kind::Branch)
            {
                Some(Kind::Module) => return (self.global(name), crossed),
                Some(Kind::Function) => nonlocal = true,
                _ => {}
            }
        }
        (None, crossed)
    }
}
