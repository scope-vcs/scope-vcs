use crate::{
    python_exports::{compound_header, target_names, top_level_position},
    python_expression_locals::{ExpressionLocals, walrus_targets},
    python_imports::{ImportRequest, loader_requests},
    python_lexer::Token,
    python_loader_values::{Callee, Loader, Value, merge},
    python_patterns::CasePattern,
    python_sequences::{elements, starred, unparenthesized},
};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Module,
    Function,
    Class,
    Branch,
}

struct Frame<'a> {
    indent: usize,
    kind: Kind,
    owner: Kind,
    bindings: BTreeMap<&'a str, Value<'a>>,
    cleared: Vec<&'a str>,
    subject: Value<'a>,
}

struct DeferredCall<'t, 'a> {
    scope: usize,
    callee: Callee<'a>,
    value: Option<Value<'a>>,
    call: &'t [Token<'a>],
}

enum Target<'a> {
    Name(&'a str),
    Attribute(Loader),
}

struct Tracker<'t, 'a> {
    frames: Vec<Frame<'a>>,
    deferred: Vec<DeferredCall<'t, 'a>>,
    requests: Vec<Result<ImportRequest, String>>,
}

pub(crate) fn dynamic_imports(tokens: &[Token<'_>]) -> Vec<Result<ImportRequest, String>> {
    let mut tracker = Tracker {
        frames: vec![Frame {
            indent: 0,
            kind: Kind::Module,
            owner: Kind::Module,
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
            cleared: Vec::new(),
            subject: Value::Unrelated,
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
    fn bind(&mut self, name: &'a str, value: Value<'a>) {
        if let Some(frame) = self.frames.last_mut() {
            frame.bindings.insert(name, value);
        }
    }

    fn bind_attribute(&mut self, loader: Loader, value: Value<'a>) {
        let owner = self.frames.last().map_or(Kind::Module, |frame| frame.owner);
        if owner == Kind::Module {
            return self.bind(loader.attribute(), value);
        }
        for frame in &mut self.frames {
            frame.bindings.insert(loader.attribute(), Value::Uncertain);
        }
    }

    fn store(&mut self, target: Target<'a>, value: Value<'a>) {
        match target {
            Target::Name(name) => self.bind(name, value),
            Target::Attribute(loader) => self.bind_attribute(loader, value),
        }
    }

    fn attribute_target(&self, target: &[Token<'a>]) -> Option<(Loader, bool)> {
        let [Token::Name(owner), Token::Dot, Token::Name(member)] = target else {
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
        self.frames
            .iter()
            .rev()
            .find_map(|frame| frame.bindings.get(loader.attribute()).copied())
            .unwrap_or(Value::Function(loader))
    }

    fn push(&mut self, indent: usize, kind: Kind) {
        let owner = match kind {
            Kind::Branch => self.frames.last().map_or(Kind::Module, |frame| frame.owner),
            kind @ (Kind::Module | Kind::Function | Kind::Class) => kind,
        };
        self.frames.push(Frame {
            indent,
            kind,
            owner,
            bindings: BTreeMap::new(),
            cleared: Vec::new(),
            subject: Value::Unrelated,
        });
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

    fn local(&self, name: &str) -> Option<Value<'a>> {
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

    fn resolve(&self, name: &str) -> (Option<Value<'a>>, Option<usize>) {
        let mut crossed = false;
        for (index, frame) in self.frames.iter().enumerate().rev() {
            if crossed && frame.owner == Kind::Class {
                continue;
            }
            if let Some(value) = frame.bindings.get(name) {
                let scope = self.frames[..=index]
                    .iter()
                    .rposition(|frame| frame.kind != Kind::Branch)
                    .unwrap_or(0);
                return (Some(*value), crossed.then_some(scope));
            }
            crossed |= frame.kind == Kind::Function;
        }
        (None, crossed.then_some(0))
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
                for name in target_names(&targets[..end]) {
                    self.bind(name, value);
                }
            }
            [Token::Name("match"), subject @ ..] => {
                let subject = self.supplied(subject);
                self.push(width, Kind::Branch);
                if let Some(frame) = self.frames.last_mut() {
                    frame.subject = subject;
                }
            }
            header => {
                self.push(width, Kind::Branch);
                let with = header.first() == Some(&Token::Name("with"));
                let mut item = 1;
                for (index, pair) in header.windows(2).enumerate() {
                    if let [Token::Name("as"), Token::Name(name)] = pair {
                        let value = match with {
                            true => self.supplied(&header[item.min(index)..index]),
                            false => Value::Unrelated,
                        };
                        item = index + 2;
                        self.bind(name, value);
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
            [Token::Name("del"), rest @ ..] => {
                for target in rest.split(|token| *token == Token::Comma) {
                    let target = target
                        .iter()
                        .filter(|token| !matches!(token, Token::Open(_) | Token::Close))
                        .copied()
                        .collect::<Vec<_>>();
                    if let [Token::Name(name)] = target[..] {
                        let owner = self.frames.last().map_or(Kind::Module, |frame| frame.owner);
                        self.bind(name, deleted(owner, name));
                    } else {
                        self.write_attribute(&target, Value::Unrelated);
                    }
                }
            }
            [Token::Name("global" | "nonlocal"), rest @ ..] => {
                for name in rest.iter().filter_map(|token| token.name()) {
                    if self.resolve(name).0.is_some_and(Value::may_load) {
                        for frame in &mut self.frames {
                            if let Some(value) = frame.bindings.get_mut(name) {
                                *value = Value::Uncertain;
                            }
                        }
                        self.bind(name, Value::Uncertain);
                    }
                }
            }
            [Token::Name(name), Token::Colon, rest @ ..] => {
                if let Some(equals) = top_level_position(rest, Token::Equals) {
                    let value = self.evaluate(&rest[equals + 1..]);
                    self.bind(name, value);
                }
            }
            [Token::Name(name), Token::PlusEquals, ..] => self.bind(name, Value::Unrelated),
            [
                Token::Name(_),
                Token::Dot,
                Token::Name(_),
                Token::Colon,
                rest @ ..,
            ] => {
                if let Some(equals) = top_level_position(rest, Token::Equals) {
                    let value = self.evaluate(&rest[equals + 1..]);
                    self.write_attribute(&statement[..3], value);
                }
            }
            [
                Token::Name(_),
                Token::Dot,
                Token::Name(_),
                Token::PlusEquals,
                ..,
            ] => {
                self.write_attribute(&statement[..3], Value::Unrelated);
            }
            statement => self.assign(statement),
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
        let value = if self.evaluate(value).may_load() {
            Value::Uncertain
        } else {
            Value::Unrelated
        };
        bindings.extend(
            target_names(target)
                .into_iter()
                .map(|name| (Target::Name(name), value)),
        );
        let attributes = (0..target.len().saturating_sub(2))
            .filter(|&index| index == 0 || target[index - 1] != Token::Dot)
            .filter_map(|index| self.attribute_target(&target[index..index + 3]));
        bindings
            .extend(attributes.map(|(loader, _)| (Target::Attribute(loader), Value::Uncertain)));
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
        for (index, token) in tokens.iter().enumerate() {
            let Token::Name(name) = *token else {
                continue;
            };
            if tokens.get(index + 1) != Some(&Token::Open(b'(')) {
                continue;
            }
            let previous = index.checked_sub(1).map(|previous| tokens[previous]);
            let callee = match previous {
                Some(Token::Name("def" | "class")) => continue,
                Some(Token::Dot) => {
                    let owner = index.checked_sub(2).map(|owner| tokens[owner]);
                    let qualified = index
                        .checked_sub(3)
                        .is_some_and(|before| tokens[before] == Token::Dot);
                    match (owner, qualified) {
                        (Some(Token::Name(owner)), false) => Callee::Attribute(owner, name),
                        _ => continue,
                    }
                }
                _ => Callee::Name(name),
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
            let call = &tokens[index + 2..];
            let (value, scope) = self.resolve(callee.binding());
            let value = callee.called(value, |loader| self.state(loader));
            match scope {
                Some(scope) => self.deferred.push(DeferredCall {
                    scope,
                    callee,
                    value,
                    call,
                }),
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

fn deleted<'a>(owner: Kind, name: &str) -> Value<'a> {
    match (owner, name) {
        (Kind::Module, "__import__") => Value::Builtin,
        _ => Value::Unrelated,
    }
}

fn parameters<'t, 'a>(signature: &'t [Token<'a>]) -> Vec<(&'a str, &'t [Token<'a>])> {
    let Some(Token::Open(b'(')) = signature.first() else {
        return Vec::new();
    };
    let mut depth = 0_usize;
    let end = signature
        .iter()
        .position(|token| {
            if matches!(token, Token::Open(_)) {
                depth += 1;
            } else if *token == Token::Close {
                depth = depth.saturating_sub(1);
            }
            depth == 0
        })
        .unwrap_or(signature.len());
    let mut found = Vec::new();
    let mut rest = &signature[1..end];
    loop {
        let comma = top_level_position(rest, Token::Comma).unwrap_or(rest.len());
        let stars = rest[..comma]
            .iter()
            .take_while(|token| **token == Token::Star)
            .count();
        if let [Token::Name(name), tail @ ..] = &rest[stars..comma] {
            let default = top_level_position(tail, Token::Equals)
                .map_or(&[][..], |equals| &tail[equals + 1..]);
            found.push((*name, default));
        }
        let Some(next) = rest.get(comma + 1..) else {
            return found;
        };
        rest = next;
    }
}
