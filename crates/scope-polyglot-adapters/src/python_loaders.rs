use crate::{
    python_exports::{compound_header, top_level_position},
    python_expression_locals::{ExpressionLocals, walrus_targets},
    python_imports::{ImportRequest, loader_requests},
    python_lexer::Token,
    python_loader_calls::callee_before,
    python_loader_scopes::{Frame, Kind},
    python_loader_values::{Callee, Loader, Value, merge},
    python_patterns::CasePattern,
    python_sequences::{dotted_path, elements, parameters, starred, unparenthesized, with_items},
};
use std::collections::BTreeMap;

struct DeferredCall<'t, 'a> {
    scope: usize,
    callee: Callee<'a>,
    receiver: Option<Value<'a>>,
    value: Option<Value<'a>>,
    call: &'t [Token<'a>],
}

enum Target<'a> {
    Name(&'a str),
    Attribute(Loader),
}

pub(crate) struct Tracker<'t, 'a> {
    pub(crate) frames: Vec<Frame<'a>>,
    deferred: Vec<DeferredCall<'t, 'a>>,
    requests: Vec<Result<ImportRequest, String>>,
}

pub(crate) fn dynamic_imports(tokens: &[Token<'_>]) -> Vec<Result<ImportRequest, String>> {
    let mut tracker = Tracker {
        frames: vec![Frame {
            bindings: BTreeMap::from([
                ("__import__", Value::Builtin),
                (
                    Loader::ImportModule.attribute(),
                    Value::Function(Loader::ImportModule),
                ),
                (
                    Loader::BuiltinImport.attribute(),
                    Value::Function(Loader::BuiltinImport),
                ),
            ]),
            ..Frame::new(0, Kind::Module, Kind::Module)
        }],
        deferred: Vec::new(),
        requests: Vec::new(),
    };
    for line in tokens.split(|token| *token == Token::Newline) {
        let (width, line) = match line {
            [Token::Indent(width), rest @ ..] => (*width, rest),
            line => (0, line),
        };
        if line.is_empty() {
            continue;
        }
        while tracker.frames.len() > 1
            && tracker
                .frames
                .last()
                .is_some_and(|frame| frame.indent >= width)
        {
            tracker.pop();
        }
        match compound_header(line) {
            Some((_, colon)) => {
                tracker.header(width, &line[..colon]);
                tracker.statements(&line[colon + 1..]);
            }
            None => tracker.statements(line),
        }
    }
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
        for frame in &mut self.frames {
            frame.bindings.insert(loader.attribute(), Value::Uncertain);
        }
        if let Some(module) = self.frames.first_mut() {
            module.escaped.push((loader.attribute(), Value::Uncertain));
        }
        self.observe_attribute();
    }

    pub(crate) fn observe_name(&mut self, scope: usize, name: &str, value: Value<'a>) {
        let frames = &self.frames;
        for call in &mut self.deferred {
            if call.scope == scope && call.callee.binding() == name {
                call.receiver = Some(value);
                let current = call
                    .callee
                    .called(call.receiver, |loader| state(frames, loader));
                call.value = merge(call.value, current);
            }
        }
    }

    fn observe_attribute(&mut self) {
        let frames = &self.frames;
        for call in &mut self.deferred {
            let current = call
                .callee
                .called(call.receiver, |loader| state(frames, loader));
            call.value = merge(call.value, current);
        }
    }

    fn escaped_writes(&self, call: &mut DeferredCall<'t, 'a>) {
        for (index, frame) in self.frames.iter().enumerate() {
            for (name, value) in &frame.escaped {
                let current = match Loader::attribute_named(name) {
                    Some(loader) => call.callee.called(call.receiver, |found| {
                        if found == loader {
                            *value
                        } else {
                            self.state(found)
                        }
                    }),
                    None if index == call.scope && *name == call.callee.binding() => call
                        .callee
                        .called(Some(*value), |loader| self.state(loader)),
                    None => None,
                };
                call.value = merge(call.value, current);
            }
        }
    }

    fn store(&mut self, target: Target<'a>, value: Value<'a>) {
        match target {
            Target::Name(name) => self.bind(name, value),
            Target::Attribute(loader) => self.bind_attribute(loader, value),
        }
    }

    fn attribute_target(&self, target: &[Token<'a>]) -> Option<(Loader, bool)> {
        let [owner, member] = dotted_path(target)?[..] else {
            return None;
        };
        match self.resolve(owner).0? {
            Value::Module(module) => Loader::of(module, member).map(|loader| (loader, true)),
            Value::Uncertain => Loader::named(member).map(|loader| (loader, false)),
            Value::Function(_) | Value::Builtin | Value::Unrelated => None,
        }
    }

    fn write_attribute(&mut self, target: &[Token<'a>], value: Value<'a>) {
        if let Some((loader, certain)) = self.attribute_target(target) {
            self.bind_attribute(loader, if certain { value } else { Value::Uncertain });
        }
    }

    fn state(&self, loader: Loader) -> Value<'a> {
        state(&self.frames, loader)
    }

    fn pop(&mut self) {
        let Some(mut frame) = self.frames.pop() else {
            return;
        };
        let scope = self.frames.len();
        if frame.kind == Kind::Branch {
            for name in std::mem::take(&mut frame.cleared) {
                frame.bindings.insert(name, deleted(frame.owner, name));
            }
            for (name, value) in frame.bindings {
                let merged = merge(self.local(name), Some(value)).unwrap_or(value);
                self.bind(name, merged);
            }
            return;
        }
        let (settled, pending) = std::mem::take(&mut self.deferred)
            .into_iter()
            .partition::<Vec<_>, _>(|call| call.scope == scope);
        self.deferred = pending;
        for call in settled {
            let last = call.callee.called(
                frame.bindings.get(call.callee.binding()).copied(),
                |loader| {
                    frame
                        .bindings
                        .get(loader.attribute())
                        .copied()
                        .unwrap_or_else(|| self.state(loader))
                },
            );
            self.emit(call.callee, merge(call.value, last), call.call);
        }
    }

    fn header(&mut self, width: usize, header: &'t [Token<'a>]) {
        let header = match header {
            [Token::Name("async"), rest @ ..] => rest,
            header => header,
        };
        if let Some(pattern) = CasePattern::parse(header) {
            let subject = self
                .frames
                .last()
                .map_or(Value::Unrelated, |frame| frame.subject);
            self.push(width, Kind::Branch);
            for name in pattern.captures {
                self.bind(name, subject);
            }
            self.bound_calls(pattern.guard);
            return;
        }
        self.bound_calls(header);
        match header {
            [Token::Name("def"), Token::Name(name), signature @ ..] => {
                self.bind(name, Value::Unrelated);
                let parameters = parameters(signature)
                    .into_iter()
                    .map(|(parameter, default)| (parameter, self.supplied(default)))
                    .collect::<Vec<_>>();
                self.push(width, Kind::Function);
                for (parameter, value) in parameters {
                    self.bind(parameter, value);
                }
            }
            [Token::Name("class"), Token::Name(name), ..] => {
                self.bind(name, Value::Unrelated);
                self.push(width, Kind::Class);
            }
            [Token::Name("for"), targets @ ..] => {
                self.push(width, Kind::Branch);
                let end = top_level_position(targets, Token::Name("in")).unwrap_or(targets.len());
                let value = self.supplied(targets.get(end + 1..).unwrap_or_default());
                let mut bindings = Vec::new();
                self.opaque(&targets[..end], value, &mut bindings);
                for (target, value) in bindings {
                    self.store(target, value);
                }
            }
            [Token::Name("match"), subject @ ..] => {
                let subject = self.supplied(subject);
                self.push(width, Kind::Branch);
                if let Some(frame) = self.frames.last_mut() {
                    frame.subject = subject;
                }
            }
            [Token::Name("with"), items @ ..] => {
                self.push(width, Kind::Branch);
                for (manager, target) in with_items(items) {
                    let mut bindings = Vec::new();
                    self.opaque(target, self.supplied(manager), &mut bindings);
                    for (target, value) in bindings {
                        self.store(target, value);
                    }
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

    fn supplied(&self, source: &[Token<'a>]) -> Value<'a> {
        if self.references_loader(source) {
            Value::Uncertain
        } else {
            Value::Unrelated
        }
    }

    fn statements(&mut self, line: &'t [Token<'a>]) {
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
                    return self.overwrite(&statement[..operator], Value::Unrelated);
                }
                match (
                    top_level_position(statement, Token::Colon),
                    top_level_position(statement, Token::Equals),
                ) {
                    (Some(colon), Some(equals)) if colon < equals => {
                        let value = self.evaluate(&statement[equals + 1..]);
                        self.overwrite(&statement[..colon], value);
                    }
                    _ => self.assign(statement),
                }
            }
        }
    }

    fn overwrite(&mut self, target: &[Token<'a>], value: Value<'a>) {
        match unparenthesized(target) {
            [Token::Name(name)] => self.bind(name, value),
            target => self.write_attribute(target, value),
        }
    }

    fn delete(&mut self, targets: &[Token<'a>]) {
        let targets = unparenthesized(targets);
        if let [Token::Name(name)] = targets {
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
        for (target, value) in bindings {
            self.store(target, value);
        }
    }

    fn unpack(
        &self,
        target: &[Token<'a>],
        value: &[Token<'a>],
        bindings: &mut Vec<(Target<'a>, Value<'a>)>,
    ) {
        let target = unparenthesized(target);
        if let [Token::Name(name)] = target {
            bindings.push((Target::Name(name), self.evaluate(value)));
            return;
        }
        if let Some((loader, certain)) = self.attribute_target(target) {
            let value = if certain {
                self.evaluate(value)
            } else {
                Value::Uncertain
            };
            bindings.push((Target::Attribute(loader), value));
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
        self.opaque(target, self.evaluate(value), bindings);
    }

    fn opaque(
        &self,
        target: &[Token<'a>],
        value: Value<'a>,
        bindings: &mut Vec<(Target<'a>, Value<'a>)>,
    ) {
        let value = if value.may_load() {
            Value::Uncertain
        } else {
            Value::Unrelated
        };
        let target = unparenthesized(target);
        let target = target.strip_prefix(&[Token::Star]).unwrap_or(target);
        if let [Token::Name(name)] = target {
            return bindings.push((Target::Name(name), value));
        }
        if let Some((loader, _)) = self.attribute_target(target) {
            return bindings.push((Target::Attribute(loader), Value::Uncertain));
        }
        for element in elements(target).unwrap_or_default() {
            if element.len() < target.len() {
                self.opaque(element, value, bindings);
            }
        }
    }

    fn evaluate(&self, value: &[Token<'a>]) -> Value<'a> {
        match unparenthesized(value) {
            [Token::Name(name)] => match self.resolve(name).0 {
                Some(Value::Builtin) => self.state(Loader::BuiltinImport),
                found => found.unwrap_or(Value::Unrelated),
            },
            [Token::Name(owner), Token::Dot, Token::Name(member)] => match self.resolve(owner).0 {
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

    fn references_loader(&self, value: &[Token<'a>]) -> bool {
        let locals = ExpressionLocals::new(value);
        value.iter().enumerate().any(|(index, token)| {
            let Token::Name(name) = *token else {
                return false;
            };
            if index > 0 && value[index - 1] == Token::Dot
                || locals.declares(index)
                || locals.shadows(index, name)
            {
                return false;
            }
            match (self.resolve(name).0, &value[index + 1..]) {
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
            let mut words = part.iter().filter_map(|token| token.name());
            let Some(first) = words.next() else {
                continue;
            };
            let dotted = part.contains(&Token::Dot);
            match (words.next(), words.next()) {
                (Some("as"), Some(alias)) if !dotted => self.bind(alias, Value::module(first)),
                (Some("as"), Some(alias)) => self.bind(alias, Value::Unrelated),
                _ => self.bind(first, Value::module(first)),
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
            if self.resolve(name).0.is_some_and(Value::may_load) {
                self.bind(name, Value::Uncertain);
            }
        }
    }

    fn bound_calls(&mut self, tokens: &'t [Token<'a>]) {
        let targets = walrus_targets(tokens)
            .into_iter()
            .map(|(name, value)| (name, self.evaluate(&tokens[value])))
            .collect::<Vec<_>>();
        for (name, value) in targets {
            let conditional = merge(self.resolve(name).0, Some(value)).unwrap_or(value);
            self.bind(name, conditional);
        }
        self.calls(tokens);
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
            if locals.shadows(index, callee.binding()) {
                let fed = locals
                    .sources(index, callee.binding())
                    .any(|source| self.references_loader(&tokens[source]));
                if fed && callee.may_name_loader() {
                    self.uncertain(callee);
                }
                continue;
            }
            let call = &tokens[open + 1..];
            let (receiver, scope) = self.resolve_from(callee.binding(), locals.deferred(index));
            let value = callee.called(receiver, |loader| self.state(loader));
            match scope {
                Some(scope) => {
                    let mut deferred = DeferredCall {
                        scope,
                        callee,
                        receiver,
                        value,
                        call,
                    };
                    self.escaped_writes(&mut deferred);
                    self.deferred.push(deferred);
                }
                None => self.emit(callee, value, call),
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

    fn uncertain(&mut self, callee: Callee<'a>) {
        self.requests.push(Err(format!(
            "dynamic import through a loader binding that may have been rebound: {}",
            callee.describe()
        )));
    }
}

fn state<'a>(frames: &[Frame<'a>], loader: Loader) -> Value<'a> {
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
