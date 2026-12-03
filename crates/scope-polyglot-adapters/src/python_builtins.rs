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
    "_contextvars",
    "_datetime",
    "_locale",
    "_opcode",
    "_signal",
    "_tokenize",
    "_types",
    "_typing",
    "_winapi",
    "array",
    "binascii",
    "cmath",
    "fcntl",
    "grp",
    "math",
    "mmap",
    "msvcrt",
    "nt",
    "posix",
    "pwd",
    "resource",
    "select",
    "spwd",
    "syslog",
    "termios",
    "unicodedata",
    "winreg",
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
