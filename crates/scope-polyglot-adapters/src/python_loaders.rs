use crate::{
    python_exports::{compound_header, target_names, top_level_position},
    python_expression_locals::{ExpressionLocals, walrus_targets},
    python_imports::{ImportRequest, loader_requests},
    python_lexer::Token,
    python_patterns::CasePattern,
};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Loader {
    ImportModule,
    BuiltinImport,
}

impl Loader {
    fn of(module: &str, member: &str) -> Option<Self> {
        match (module, member) {
            ("importlib", "import_module") => Some(Self::ImportModule),
            ("builtins", "__import__") => Some(Self::BuiltinImport),
            _ => None,
        }
    }

    fn is_member(member: &str) -> bool {
        matches!(member, "import_module" | "__import__")
    }

    fn wildcard_exports(module: &str) -> &'static [&'static str] {
        match module {
            "importlib" => &["import_module", "invalidate_caches", "reload"],
            _ => &[],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Value<'a> {
    Module(&'a str),
    Function(Loader),
    Unrelated,
    Uncertain,
}

impl<'a> Value<'a> {
    fn module(name: &'a str) -> Self {
        if matches!(name, "importlib" | "builtins") {
            Self::Module(name)
        } else {
            Self::Unrelated
        }
    }

    fn may_load(self) -> bool {
        self != Self::Unrelated
    }
}

fn merge<'a>(previous: Option<Value<'a>>, next: Option<Value<'a>>) -> Option<Value<'a>> {
    match (previous, next) {
        (None, value) | (value, None) => value,
        (Some(previous), Some(next)) if previous == next => Some(next),
        (Some(_), Some(_)) => Some(Value::Uncertain),
    }
}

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
}

#[derive(Clone, Copy)]
enum Callee<'a> {
    Name(&'a str),
    Attribute(&'a str, &'a str),
}

impl<'a> Callee<'a> {
    fn binding(self) -> &'a str {
        match self {
            Self::Name(name) | Self::Attribute(name, _) => name,
        }
    }

    fn describe(self) -> String {
        match self {
            Self::Name(name) => name.to_owned(),
            Self::Attribute(owner, member) => format!("{owner}.{member}"),
        }
    }
}

struct DeferredCall<'t, 'a> {
    scope: usize,
    callee: Callee<'a>,
    value: Option<Value<'a>>,
    call: &'t [Token<'a>],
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
            bindings: BTreeMap::from([("__import__", Value::Function(Loader::BuiltinImport))]),
            cleared: Vec::new(),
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
            let last = frame.bindings.get(call.callee.binding()).copied();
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
            self.push(width, Kind::Branch);
            for name in pattern.captures {
                self.bind(name, Value::Unrelated);
            }
            self.bound_calls(pattern.guard);
            return;
        }
        self.bound_calls(header);
        match header {
            [Token::Name("def"), Token::Name(name), signature @ ..] => {
                self.bind(name, Value::Unrelated);
                self.push(width, Kind::Function);
                for parameter in parameters(signature) {
                    self.bind(parameter, Value::Unrelated);
                }
            }
            [Token::Name("class"), Token::Name(name), ..] => {
                self.bind(name, Value::Unrelated);
                self.push(width, Kind::Class);
            }
            [Token::Name("for"), targets @ ..] => {
                self.push(width, Kind::Branch);
                let end = top_level_position(targets, Token::Name("in")).unwrap_or(targets.len());
                for name in target_names(&targets[..end]) {
                    self.bind(name, Value::Unrelated);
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
                    let mut tokens = target
                        .iter()
                        .filter(|token| !matches!(token, Token::Open(_) | Token::Close));
                    if let (Some(Token::Name(name)), None) = (tokens.next(), tokens.next()) {
                        let owner = self.frames.last().map_or(Kind::Module, |frame| frame.owner);
                        self.bind(name, deleted(owner, name));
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
        for (name, value) in bindings {
            self.bind(name, value);
        }
    }

    fn unpack(
        &self,
        target: &[Token<'a>],
        value: &[Token<'a>],
        bindings: &mut Vec<(&'a str, Value<'a>)>,
    ) {
        let target = unparenthesized(target);
        if let [Token::Name(name)] = target {
            bindings.push((name, self.evaluate(value)));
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
        bindings.extend(target_names(target).into_iter().map(|name| (name, value)));
    }

    fn evaluate(&self, value: &[Token<'a>]) -> Value<'a> {
        match unparenthesized(value) {
            [Token::Name(name)] => self.resolve(name).0.unwrap_or(Value::Unrelated),
            [Token::Name(owner), Token::Dot, Token::Name(member)] => match self.resolve(owner).0 {
                Some(Value::Module(module)) => {
                    Loader::of(module, member).map_or(Value::Unrelated, Value::Function)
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
            for export in module.map_or(&[][..], Loader::wildcard_exports) {
                let loader = module.and_then(|module| Loader::of(module, export));
                self.bind(export, loader.map_or(Value::Unrelated, Value::Function));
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
            self.bind(bound, loader.map_or(Value::Unrelated, Value::Function));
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
                continue;
            }
            let call = &tokens[index + 2..];
            match self.resolve(callee.binding()) {
                (value, Some(scope)) => self.deferred.push(DeferredCall {
                    scope,
                    callee,
                    value,
                    call,
                }),
                (value, None) => self.emit(callee, value, call),
            }
        }
    }

    fn emit(&mut self, callee: Callee<'a>, value: Option<Value<'a>>, call: &[Token<'_>]) {
        let (loader, name) = match (callee, value) {
            (Callee::Name(name), Some(Value::Function(loader))) => (loader, name),
            (Callee::Attribute(_, member), Some(Value::Module(module))) => {
                match Loader::of(module, member) {
                    Some(loader) => (loader, member),
                    None => return,
                }
            }
            (Callee::Name(_), Some(Value::Uncertain)) => return self.uncertain(callee),
            (Callee::Attribute(_, member), Some(Value::Uncertain)) if Loader::is_member(member) => {
                return self.uncertain(callee);
            }
            _ => return,
        };
        self.requests.extend(loader_requests(loader, name, call));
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
        (Kind::Module, "__import__") => Value::Function(Loader::BuiltinImport),
        _ => Value::Unrelated,
    }
}

fn grouped<'t, 'a>(tokens: &'t [Token<'a>]) -> Option<(u8, &'t [Token<'a>])> {
    let [Token::Open(open), inner @ .., Token::Close] = tokens else {
        return None;
    };
    let mut depth = 0_usize;
    for token in inner {
        match token {
            Token::Open(_) => depth += 1,
            Token::Close => depth = depth.checked_sub(1)?,
            Token::Name(_)
            | Token::Str(_)
            | Token::Dot
            | Token::Comma
            | Token::Colon
            | Token::Semicolon
            | Token::Star
            | Token::Equals
            | Token::PlusEquals
            | Token::Walrus
            | Token::Newline
            | Token::Indent(_)
            | Token::Other => {}
        }
    }
    (depth == 0).then_some((*open, inner))
}

fn unparenthesized<'t, 'a>(mut tokens: &'t [Token<'a>]) -> &'t [Token<'a>] {
    while let Some((b'(', inner)) = grouped(tokens) {
        if inner.is_empty() || top_level_position(inner, Token::Comma).is_some() {
            break;
        }
        tokens = inner;
    }
    tokens
}

fn elements<'t, 'a>(tokens: &'t [Token<'a>]) -> Option<Vec<&'t [Token<'a>]>> {
    let tokens = unparenthesized(tokens);
    let sequence = match grouped(tokens) {
        _ if top_level_position(tokens, Token::Comma).is_some() => tokens,
        Some((b'(' | b'[', inner)) => inner,
        _ => return None,
    };
    let mut parts = Vec::new();
    let mut rest = sequence;
    while let Some(comma) = top_level_position(rest, Token::Comma) {
        parts.push(&rest[..comma]);
        rest = &rest[comma + 1..];
    }
    if !rest.is_empty() {
        parts.push(rest);
    }
    Some(parts)
}

fn starred(element: &[Token<'_>]) -> bool {
    element.first() == Some(&Token::Star)
}

fn parameters<'a>(signature: &[Token<'a>]) -> Vec<&'a str> {
    let mut names = Vec::new();
    let mut depth = 0_usize;
    let mut expecting = true;
    for token in signature {
        if matches!(token, Token::Open(_)) {
            depth += 1;
        } else if *token == Token::Close {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                break;
            }
        } else if depth == 1 && *token == Token::Comma {
            expecting = true;
        } else if depth == 1 && *token != Token::Star {
            if let (Token::Name(name), true) = (token, expecting) {
                names.push(*name);
            }
            expecting = false;
        }
    }
    names
}
