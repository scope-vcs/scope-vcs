#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Loader {
    ImportModule,
    BuiltinImport,
    ImportlibImport,
}

impl Loader {
    pub(crate) fn of(module: &str, member: &str) -> Option<Self> {
        match (module, member) {
            ("importlib", "import_module") => Some(Self::ImportModule),
            ("builtins", "__import__") => Some(Self::BuiltinImport),
            ("importlib", "__import__") => Some(Self::ImportlibImport),
            _ => None,
        }
    }

    pub(crate) const ALL: [Self; 3] = [
        Self::ImportModule,
        Self::BuiltinImport,
        Self::ImportlibImport,
    ];

    pub(crate) fn named(member: &str) -> Vec<Self> {
        Self::ALL
            .into_iter()
            .filter(|loader| loader.member() == member)
            .collect()
    }

    pub(crate) fn attribute_named(attribute: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|loader| loader.attribute() == attribute)
    }

    pub(crate) fn is_member(member: &str) -> bool {
        Self::ALL
            .into_iter()
            .any(|loader| loader.member() == member)
    }

    fn member(self) -> &'static str {
        match self {
            Self::ImportModule => "import_module",
            Self::BuiltinImport | Self::ImportlibImport => "__import__",
        }
    }

    pub(crate) fn attribute(self) -> &'static str {
        match self {
            Self::ImportModule => "importlib.import_module",
            Self::BuiltinImport => "builtins.__import__",
            Self::ImportlibImport => "importlib.__import__",
        }
    }

    pub(crate) fn wildcard_exports(module: &str) -> &'static [&'static str] {
        match module {
            "importlib" => &["__import__", "import_module", "invalidate_caches", "reload"],
            _ => &[],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Value<'a> {
    Module(&'a str),
    Function(Loader),
    Builtin,
    Unrelated,
    Uncertain,
}

impl<'a> Value<'a> {
    pub(crate) fn module(name: &'a str) -> Self {
        if matches!(name, "importlib" | "builtins") {
            Self::Module(name)
        } else {
            Self::Unrelated
        }
    }

    pub(crate) fn may_load(self) -> bool {
        self != Self::Unrelated
    }
}

pub(crate) fn merge<'a>(previous: Option<Value<'a>>, next: Option<Value<'a>>) -> Option<Value<'a>> {
    match (previous, next) {
        (None, value) | (value, None) => value,
        (Some(previous), Some(next)) if previous == next => Some(next),
        (Some(_), Some(_)) => Some(Value::Uncertain),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Callee<'a> {
    Name(&'a str),
    Attribute(&'a str, &'a str),
}

impl<'a> Callee<'a> {
    pub(crate) fn binding(self) -> &'a str {
        match self {
            Self::Name(name) | Self::Attribute(name, _) => name,
        }
    }

    pub(crate) fn member(self) -> &'a str {
        match self {
            Self::Name(name) | Self::Attribute(_, name) => name,
        }
    }

    pub(crate) fn may_name_loader(self) -> bool {
        match self {
            Self::Name(_) => true,
            Self::Attribute(_, member) => Loader::is_member(member),
        }
    }

    pub(crate) fn describe(self) -> String {
        match self {
            Self::Name(name) => name.to_owned(),
            Self::Attribute(owner, member) => format!("{owner}.{member}"),
        }
    }

    pub(crate) fn called(
        self,
        value: Option<Value<'a>>,
        state: impl Fn(Loader) -> Value<'a>,
    ) -> Option<Value<'a>> {
        Some(match (self, value?) {
            (Self::Name(_), Value::Builtin) => state(Loader::BuiltinImport),
            (Self::Name(_), value) => value,
            (Self::Attribute(_, member), Value::Module(module)) => {
                Loader::of(module, member).map_or(Value::Unrelated, state)
            }
            (Self::Attribute(_, member), Value::Uncertain) if Loader::is_member(member) => {
                Value::Uncertain
            }
            (Self::Attribute(..), _) => Value::Unrelated,
        })
    }
}
