use super::{
    python_exports::top_level_position,
    python_expression_locals::{ExpressionLocals, walrus_targets},
    python_imports::{ImportRequest, loader_requests, shown},
    python_lexer::Token,
    python_loader_calls::callee_before,
    python_loader_flow::{
        Bindings, Declarations, Line, LoopWork, logical_lines, scope_declarations,
    },
    python_loader_locals::{ScopeLocals, scope_locals},
    python_loader_scopes::{Frame, Kind, Link},
    python_loader_sources::{ALIAS_DEPTH, DeferredCall, Source, join},
    python_loader_values::{Callee, Loader, Value, merge},
    python_patterns::CasePattern,
    python_sequences::{
        assigned_value, dotted_path, elements, parameters, starred, unparenthesized, with_items,
    },
};
use std::{collections::HashSet, ops::Range};

enum Target<'a> {
    Name(&'a str),
    Attribute(Vec<Loader>),
}

type Binding<'a> = (Target<'a>, Value<'a>, Vec<Source<'a>>);

pub(crate) struct Tracker<'t, 'a> {
    pub(crate) frames: Vec<Frame<'a>>,
    pub(crate) deferred: Vec<DeferredCall<'t, 'a>>,
    pub(crate) links: Vec<Link<'a>>,
    pub(crate) requests: Vec<Result<ImportRequest, String>>,
    pub(crate) lines: Vec<Line<'t, 'a>>,
    pub(crate) declarations: Declarations<'a>,
    pub(crate) scope_locals: ScopeLocals<'a>,
    pub(crate) loop_entry: Option<Bindings<'a>>,
    pub(crate) work: LoopWork<'a>,
}

pub(crate) fn dynamic_imports(tokens: &[Token<'_>]) -> Vec<Result<ImportRequest, String>> {
    let lines = logical_lines(tokens);
    let mut tracker = Tracker {
        frames: vec![Frame {
            bindings: Loader::ALL
                .into_iter()
                .map(|loader| (loader.attribute(), Value::Function(loader)))
                .chain([("__import__", Value::Builtin)])
                .collect(),
            ..Frame::new(0, Kind::Module, Kind::Module)
        }],
        deferred: Vec::new(),
        links: Vec::new(),
        requests: Vec::new(),
        declarations: scope_declarations(&lines),
        scope_locals: scope_locals(&lines),
        lines,
        loop_entry: None,
        work: LoopWork::new(),
    };
    tracker.run(0..tracker.lines.len());
    while !tracker.frames.is_empty() {
        tracker.pop();
    }
    tracker.requests
}

impl<'t, 'a> Tracker<'t, 'a> {
    fn bind_attribute(&mut self, loader: Loader, value: Value<'a>) {
        let owner = self.frames.last().map_or(Kind::Module, |frame| frame.owner);
        if owner == Kind::Module {
            self.bind(loader.attribute(), value);
            return self.observe_attribute();
        }
        self.wrote(loader.attribute());
        for frame in &mut self.frames {
            frame.bindings.insert(loader.attribute(), Value::Uncertain);
        }
        if let Some(module) = self.frames.first_mut() {
            module.escaped.push((loader.attribute(), Value::Uncertain));
        }
        self.observe_attribute();
    }

    fn store(&mut self, target: Target<'a>, value: Value<'a>, sources: Vec<Source<'a>>) {
        match target {
            Target::Name(name) => self.bind_sourced(name, value, sources),
            Target::Attribute(loaders) => {
                for loader in loaders {
                    self.bind_attribute(loader, value);
                }
            }
        }
    }

    fn attribute_target(&self, target: &[Token<'a>]) -> Option<(Vec<Loader>, bool)> {
        let [owner, member] = dotted_path(target)?[..] else {
            return None;
        };
        let (loaders, certain) = match self.resolve(owner)? {
            Value::Module(module) => (Loader::of(module, member).into_iter().collect(), true),
            Value::Uncertain => (Loader::named(member), false),
            Value::Function(_) | Value::Builtin | Value::Unrelated => return None,
        };
        (!loaders.is_empty()).then_some((loaders, certain))
    }

    fn write_attribute(&mut self, target: &[Token<'a>], value: Value<'a>) {
        if let Some((loaders, certain)) = self.attribute_target(target) {
            let value = if certain { value } else { Value::Uncertain };
            self.store(Target::Attribute(loaders), value, Vec::new());
        }
    }

    pub(crate) fn state(&self, loader: Loader) -> Value<'a> {
        state(&self.frames, loader)
    }

    pub(crate) fn pop(&mut self) {
        let Some(mut frame) = self.frames.pop() else {
            return;
        };
        let scope = self.frames.len();
        if frame.kind == Kind::Branch {
            for name in std::mem::take(&mut frame.cleared) {
                frame.bindings.insert(name, deleted(frame.owner, name));
                frame.sources.remove(name);
            }
            for (name, value) in frame.bindings {
                let merged = merge(self.local(name), Some(value)).unwrap_or(value);
                let sources = frame.sources.remove(name).unwrap_or_default();
                let sources = join(self.local_sources(name), sources);
                self.bind_sourced(name, merged, sources);
            }
            return;
        }
        let defines = frame.defines;
        let (settled, pending) = std::mem::take(&mut self.deferred)
            .into_iter()
            .partition::<Vec<_>, _>(|call| call.scope() == scope);
        self.links
            .retain(|link| link.scope < scope && link.source.scope() < scope);
        self.deferred = pending;
        self.retire(scope, &frame);
        for call in settled {
            let last = call.called(frame.bindings.get(call.binding()).copied(), |loader| {
                frame
                    .bindings
                    .get(loader.attribute())
                    .copied()
                    .unwrap_or_else(|| self.state(loader))
            });
            self.emit(call.reported, merge(call.value, last), call.call);
        }
        if let Some(name) = defines {
            self.bind(name, Value::Unrelated);
        }
    }

    pub(crate) fn header(&mut self, width: usize, header: &'t [Token<'a>]) {
        let header = match header {
            [Token::Name("async"), rest @ ..] => rest,
            header => header,
        };
        if let [Token::Name("for"), targets @ ..] = header {
            return self.for_loop(width, targets);
        }
        self.enter_loop();
        if let [Token::Name("with"), items @ ..] = header {
            return self.with_items(width, items);
        }
        if let Some(pattern) = CasePattern::parse(header) {
            let (subject, sources) = self.frames.last().map_or_else(
                || (Value::Unrelated, Vec::new()),
                |frame| (frame.subject, frame.subject_sources.clone()),
            );
            self.push(width, Kind::Branch);
            for name in pattern.captures {
                self.bind_sourced(name, subject, sources.clone());
            }
            self.bound_calls(pattern.guard);
            return;
        }
        self.bound_calls(header);
        match header {
            [Token::Name("def"), Token::Name(name), signature @ ..] => {
                let parameters = parameters(signature)
                    .into_iter()
                    .map(|(parameter, default)| {
                        let sources = self.supplied_sources(default);
                        (parameter, self.supplied(default), sources)
                    })
                    .collect::<Vec<_>>();
                self.bind(name, Value::Unrelated);
                self.push(width, Kind::Function);
                for (parameter, value, sources) in parameters {
                    self.bind_sourced(parameter, value, sources);
                }
            }
            [Token::Name("class"), Token::Name(name), ..] => {
                self.push(width, Kind::Class);
                if let Some(frame) = self.frames.last_mut() {
                    frame.defines = Some(name);
                }
            }
            [Token::Name("match"), subject @ ..] => {
                let sources = self.supplied_sources(subject);
                let subject = self.supplied(subject);
                self.push(width, Kind::Branch);
                if let Some(frame) = self.frames.last_mut() {
                    frame.subject = subject;
                    frame.subject_sources = sources;
                }
            }
            header => {
                self.push(width, Kind::Branch);
                for pair in header.windows(2) {
                    if let [Token::Name("as"), Token::Name(name)] = pair {
                        self.bind(name, Value::Unrelated);
                        if header.first() == Some(&Token::Name("except"))
                            && let Some(frame) = self.frames.last_mut()
                        {
                            frame.cleared.push(name);
                        }
                    }
                }
            }
        }
    }

    fn with_items(&mut self, width: usize, items: &'t [Token<'a>]) {
        self.push(width, Kind::Branch);
        for (manager, target) in with_items(items) {
            self.bound_calls(manager);
            let Some(target) = target else {
                continue;
            };
            let value = (self.supplied(manager), self.supplied_sources(manager));
            self.bound_calls(target);
            let mut bindings = Vec::new();
            self.opaque(target, value, &mut bindings);
            for (target, value, sources) in bindings {
                self.store(target, value, sources);
            }
        }
    }

    fn for_loop(&mut self, width: usize, targets: &'t [Token<'a>]) {
        let end = top_level_position(targets, Token::Name("in")).unwrap_or(targets.len());
        let iterable = targets.get(end + 1..).unwrap_or_default();
        self.bound_calls(iterable);
        let value = (self.supplied(iterable), self.supplied_sources(iterable));
        self.enter_loop();
        self.bound_calls(&targets[..end]);
        self.push(width, Kind::Branch);
        let mut bindings = Vec::new();
        self.opaque(&targets[..end], value, &mut bindings);
        for (target, value, sources) in bindings {
            self.store(target, value, sources);
        }
    }

    fn supplied(&self, source: &[Token<'a>]) -> Value<'a> {
        if self.references_loader(source) {
            Value::Uncertain
        } else {
            Value::Unrelated
        }
    }

    pub(crate) fn statements(&mut self, line: &'t [Token<'a>]) {
        for statement in line.split(|token| *token == Token::Semicolon) {
            self.bound_calls(statement);
            self.simple(statement);
        }
    }

    fn simple(&mut self, statement: &[Token<'a>]) {
        match statement {
            [Token::Name("import"), rest @ ..] => self.import(rest),
            [Token::Name("from"), rest @ ..] => self.from(rest),
            [Token::Name("del"), rest @ ..] => self.delete(rest),
            [Token::Name(keyword @ ("global" | "nonlocal")), rest @ ..] => {
                let owner = match *keyword {
                    "global" => Kind::Module,
                    _ => Kind::Function,
                };
                for name in rest.iter().filter_map(|token| token.name()) {
                    self.declare(name, owner);
                }
            }
            statement => {
                if let Some(operator) = top_level_position(statement, Token::PlusEquals) {
                    return self.overwrite(&statement[..operator], Value::Unrelated, Vec::new());
                }
                match (
                    top_level_position(statement, Token::Colon),
                    top_level_position(statement, Token::Equals),
                ) {
                    (Some(colon), Some(equals)) if colon < equals => {
                        let value = &statement[equals + 1..];
                        let sources = self.sources(value);
                        self.overwrite(&statement[..colon], self.evaluate(value), sources);
                    }
                    _ => self.assign(statement),
                }
            }
        }
    }

    fn overwrite(&mut self, target: &[Token<'a>], value: Value<'a>, sources: Vec<Source<'a>>) {
        match unparenthesized(target) {
            [Token::Name(name)] => self.bind_sourced(name, value, sources),
            target => self.write_attribute(target, value),
        }
    }

    fn delete(&mut self, targets: &[Token<'a>]) {
        let targets = unparenthesized(targets);
        if let [Token::Name(name)] = targets {
            if let Some((value, sources)) = self.class_fallback(name) {
                return self.bind_sourced(name, value, sources);
            }
            let owner = self.frames.last().map_or(Kind::Module, |frame| frame.owner);
            return self.bind(name, deleted(owner, name));
        }
        if self.attribute_target(targets).is_some() {
            return self.write_attribute(targets, Value::Unrelated);
        }
        for target in elements(targets).unwrap_or_default() {
            if target.len() < targets.len() {
                self.delete(target);
            }
        }
    }

    fn assign(&mut self, statement: &[Token<'a>]) {
        let mut segments = Vec::new();
        let mut rest = statement;
        while let Some(equals) = top_level_position(rest, Token::Equals) {
            segments.push(&rest[..equals]);
            rest = &rest[equals + 1..];
        }
        let mut bindings = Vec::new();
        for target in segments {
            self.unpack(target, rest, &mut bindings);
        }
        for (target, value, sources) in bindings {
            self.store(target, value, sources);
        }
    }

    fn unpack(&self, target: &[Token<'a>], value: &[Token<'a>], bindings: &mut Vec<Binding<'a>>) {
        let target = unparenthesized(target);
        if let [Token::Name(name)] = target {
            bindings.push((
                Target::Name(name),
                self.evaluate(value),
                self.sources(value),
            ));
            return;
        }
        if let Some((loaders, certain)) = self.attribute_target(target) {
            let value = if certain {
                self.evaluate(value)
            } else {
                Value::Uncertain
            };
            bindings.push((Target::Attribute(loaders), value, Vec::new()));
            return;
        }
        if let (Some(targets), Some(values)) = (elements(target), elements(value))
            && targets.len() == values.len()
            && targets
                .iter()
                .chain(&values)
                .all(|element| !starred(element))
        {
            for (target, value) in targets.into_iter().zip(values) {
                self.unpack(target, value, bindings);
            }
            return;
        }
        self.opaque(
            target,
            (self.evaluate(value), self.sources(value)),
            bindings,
        );
    }

    fn opaque(
        &self,
        target: &[Token<'a>],
        (value, sources): (Value<'a>, Vec<Source<'a>>),
        bindings: &mut Vec<Binding<'a>>,
    ) {
        let value = if value.may_load() {
            Value::Uncertain
        } else {
            Value::Unrelated
        };
        let sources = sources.into_iter().map(Source::opaque).collect::<Vec<_>>();
        let target = unparenthesized(target);
        let target = target.strip_prefix(&[Token::Star]).unwrap_or(target);
        if let [Token::Name(name)] = target {
            return bindings.push((Target::Name(name), value, sources));
        }
        if let Some((loaders, _)) = self.attribute_target(target) {
            return bindings.push((Target::Attribute(loaders), Value::Uncertain, Vec::new()));
        }
        for element in elements(target).unwrap_or_default() {
            if element.len() < target.len() {
                self.opaque(element, (value, sources.clone()), bindings);
            }
        }
    }

    fn evaluate(&self, value: &[Token<'a>]) -> Value<'a> {
        match unparenthesized(value) {
            [Token::Name(name)] => match self.resolve(name) {
                Some(Value::Builtin) => self.state(Loader::BuiltinImport),
                found => found.unwrap_or(Value::Unrelated),
            },
            [Token::Name(owner), Token::Dot, Token::Name(member)] => match self.resolve(owner) {
                Some(Value::Module(module)) => {
                    Loader::of(module, member).map_or(Value::Unrelated, |loader| self.state(loader))
                }
                Some(Value::Uncertain) if Loader::is_member(member) => Value::Uncertain,
                _ => Value::Unrelated,
            },
            value if self.references_loader(value) => Value::Uncertain,
            _ => Value::Unrelated,
        }
    }

    pub(crate) fn references_loader(&self, value: &[Token<'a>]) -> bool {
        let locals = ExpressionLocals::new(value);
        self.loads_within(value, &locals, 0..value.len(), 0, &mut HashSet::new())
    }

    fn loads_within(
        &self,
        tokens: &[Token<'a>],
        locals: &ExpressionLocals<'a>,
        range: Range<usize>,
        follow: usize,
        followed: &mut HashSet<(Range<usize>, usize)>,
    ) -> bool {
        range.into_iter().any(|index| {
            let Token::Name(name) = tokens[index] else {
                return false;
            };
            if index > 0 && tokens[index - 1] == Token::Dot || locals.declares(index) {
                return false;
            }
            if locals.shadows(index, name) {
                return follow > 0
                    && locals.sources(index, name).any(|source| {
                        followed.insert((source.clone(), follow))
                            && self.loads_within(tokens, locals, source, follow - 1, followed)
                    });
            }
            match (
                self.resolve_from(name, locals.lookup(index)),
                &tokens[index + 1..],
            ) {
                (Some(Value::Module(_)), [Token::Dot, Token::Name(member), ..]) => {
                    Loader::is_member(member)
                }
                (Some(found), _) => found.may_load(),
                (None, _) => false,
            }
        })
    }

    fn import(&mut self, rest: &[Token<'a>]) {
        for part in rest.split(|token| *token == Token::Comma) {
            let (path, alias) = match part {
                [path @ .., Token::Name("as"), Token::Name(alias)] => (path, Some(*alias)),
                path => (path, None),
            };
            match (dotted_path(path).as_deref(), alias) {
                (Some([module]), Some(alias)) => self.bind(alias, Value::module(module)),
                (Some(_), Some(alias)) => self.bind(alias, Value::Unrelated),
                (Some([root, ..]), None) => self.bind(root, Value::module(root)),
                _ => {}
            }
        }
    }

    fn from(&mut self, rest: &[Token<'a>]) {
        let Some(import) = rest
            .iter()
            .position(|token| *token == Token::Name("import"))
        else {
            return;
        };
        let module = match &rest[..import] {
            [Token::Name(module)] => Some(*module),
            _ => None,
        };
        let names = &rest[import + 1..];
        if names.contains(&Token::Star) {
            if module != Some("importlib") {
                return self.overwritten_by_wildcard();
            }
            for export in module.map_or(&[][..], Loader::wildcard_exports) {
                let loader = module.and_then(|module| Loader::of(module, export));
                let value = loader.map_or(Value::Unrelated, |loader| self.state(loader));
                self.bind(export, value);
            }
            return;
        }
        for part in names.split(|token| *token == Token::Comma) {
            let mut words = part.iter().filter_map(|token| token.name());
            let Some(original) = words.next() else {
                continue;
            };
            let bound = match (words.next(), words.next()) {
                (Some("as"), Some(alias)) => alias,
                _ => original,
            };
            let loader = module.and_then(|module| Loader::of(module, original));
            let value = loader.map_or(Value::Unrelated, |loader| self.state(loader));
            self.bind(bound, value);
        }
    }

    fn overwritten_by_wildcard(&mut self) {
        let names = self
            .frames
            .iter()
            .flat_map(|frame| frame.bindings.keys().copied())
            .filter(|name| !name.contains('.'))
            .collect::<Vec<_>>();
        for name in names {
            if self.resolve(name).is_some_and(Value::may_load) {
                self.bind(name, Value::Uncertain);
            }
        }
    }

    fn bound_calls(&mut self, tokens: &'t [Token<'a>]) {
        let mut targets = walrus_targets(tokens);
        targets.sort_by_key(|(_, value)| (value.end, std::cmp::Reverse(value.start)));
        let locals = ExpressionLocals::new(tokens);
        let walrus = targets.iter().map(|(name, _)| *name).collect::<Vec<_>>();
        let iterated = |index: usize| {
            tokens[index]
                .name()
                .is_some_and(|name| locals.shadows(index, name) && !walrus.contains(&name))
        };
        for (name, range) in targets {
            let value = assigned_value(&tokens[range]);
            let (value, sources) = match tokens.subslice_range(value).map(Range::from) {
                Some(range) if range.clone().any(iterated) => {
                    self.iterated_value(tokens, &locals, range)
                }
                _ => (self.evaluate(value), self.sources(value)),
            };
            let conditional = merge(self.resolve(name), Some(value)).unwrap_or(value);
            let sources = join(self.local_sources(name), sources);
            self.bind_sourced(name, conditional, sources);
        }
        self.calls(tokens);
    }

    fn iterated_value(
        &self,
        tokens: &[Token<'a>],
        locals: &ExpressionLocals<'a>,
        range: Range<usize>,
    ) -> (Value<'a>, Vec<Source<'a>>) {
        let value = if self.loads_within(
            tokens,
            locals,
            range.clone(),
            ALIAS_DEPTH,
            &mut HashSet::new(),
        ) {
            Value::Uncertain
        } else {
            Value::Unrelated
        };
        (
            value,
            self.range_sources(tokens, locals, range, true, 0, &mut HashSet::new()),
        )
    }

    fn calls(&mut self, tokens: &'t [Token<'a>]) {
        let locals = ExpressionLocals::new(tokens);
        for (open, token) in tokens.iter().enumerate() {
            if *token != Token::Open(b'(') {
                continue;
            }
            let Some((callee, index)) = callee_before(tokens, open) else {
                continue;
            };
            let call = &tokens[open + 1..];
            if locals.shadows(index, callee.binding()) {
                if callee.may_name_loader() {
                    self.shadowed_call(tokens, &locals, (callee, index), call);
                }
                continue;
            }
            let lookup = locals.lookup(index);
            let receiver = self.resolve_from(callee.binding(), lookup);
            let value = callee.called(receiver, |loader| self.state(loader));
            let sources = self.reference_sources(Callee::Name(callee.binding()), lookup, false);
            if sources.is_empty() {
                self.emit(callee, value, call);
            }
            for source in sources {
                self.defer(source, callee, value, call);
            }
        }
    }

    fn emit(&mut self, callee: Callee<'a>, value: Option<Value<'a>>, call: &[Token<'_>]) {
        match value {
            Some(Value::Function(loader)) => {
                let requests = loader_requests(loader, callee.member(), call);
                self.requests.extend(requests);
            }
            Some(Value::Uncertain) => self.uncertain(callee),
            _ => {}
        }
    }

    pub(crate) fn uncertain(&mut self, callee: Callee<'a>) {
        self.requests.push(Err(format!(
            "dynamic import through a loader binding that may have been rebound: {}",
            shown(&callee.describe())
        )));
    }
}

pub(crate) fn state<'a>(frames: &[Frame<'a>], loader: Loader) -> Value<'a> {
    frames
        .iter()
        .rev()
        .find_map(|frame| frame.bindings.get(loader.attribute()).copied())
        .unwrap_or(Value::Function(loader))
}

fn deleted<'a>(owner: Kind, name: &str) -> Value<'a> {
    match (owner, name) {
        (Kind::Module, "__import__") => Value::Builtin,
        _ => Value::Unrelated,
    }
}
