#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BuiltinPrecedence {
    Always,
    InterpreterDependent,
}

const ALWAYS_BUILTIN: &[&str] = &[
    "_abc",
    "_ast",
    "_codecs",
    "_collections",
    "_frozen_importlib",
    "_frozen_importlib_external",
    "_functools",
    "_imp",
    "_io",
    "_operator",
    "_sre",
    "_stat",
    "_string",
    "_symtable",
    "_thread",
    "_tracemalloc",
    "_warnings",
    "_weakref",
    "atexit",
    "builtins",
    "errno",
    "faulthandler",
    "gc",
    "itertools",
    "marshal",
    "sys",
    "time",
];

const INTERPRETER_DEPENDENT_BUILTIN: &[&str] = &[
    "__hello__",
    "__hello_alias__",
    "__hello_only__",
    "__phello__",
    "__phello_alias__",
    "_collections_abc",
    "_contextvars",
    "_datetime",
    "_locale",
    "_opcode",
    "_signal",
    "_sitebuiltins",
    "_tokenize",
    "_types",
    "_typing",
    "_winapi",
    "abc",
    "array",
    "binascii",
    "cmath",
    "codecs",
    "fcntl",
    "genericpath",
    "grp",
    "importlib",
    "io",
    "math",
    "mmap",
    "msvcrt",
    "nt",
    "ntpath",
    "os",
    "posix",
    "posixpath",
    "pwd",
    "resource",
    "runpy",
    "select",
    "site",
    "spwd",
    "stat",
    "syslog",
    "termios",
    "unicodedata",
    "winreg",
    "zipimport",
    "zlib",
];

pub(crate) fn builtin_precedence(module: &str) -> Option<BuiltinPrecedence> {
    if ALWAYS_BUILTIN.contains(&module) {
        Some(BuiltinPrecedence::Always)
    } else if INTERPRETER_DEPENDENT_BUILTIN.contains(&module) {
        Some(BuiltinPrecedence::InterpreterDependent)
    } else {
        None
    }
}
