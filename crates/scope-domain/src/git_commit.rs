const SYSTEM_IDENTITY: &str = "Scope <noreply@scopevcs.com>";
const DEFAULT_PUSH_MESSAGE: &str = "Push from Git";
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

pub fn pruned_revision_commit(head_oid: &str) -> String {
    format!(
        "tree {EMPTY_TREE}\nauthor {SYSTEM_IDENTITY} 0 +0000\ncommitter {SYSTEM_IDENTITY} 0 +0000\n\nRevision {head_oid} was built on history that is gone\n"
    )
}

pub fn git_identity(handle: &str) -> String {
    let name = handle
        .chars()
        .filter(|character| {
            !matches!(character, '<' | '>') && !character.is_control() && !character.is_whitespace()
        })
        .collect::<String>();
    if name.is_empty() {
        return SYSTEM_IDENTITY.to_string();
    }
    format!("{name} <{name}@users.noreply.scopevcs.com>")
}

pub fn pushed_message(message: &str) -> &str {
    match message.trim_end() {
        "" => DEFAULT_PUSH_MESSAGE,
        message => message,
    }
}

pub struct CommitText {
    pub identity: String,
    pub time: i64,
    pub message: String,
}

impl CommitText {
    pub fn new(author: &str, time: i64, message: &str) -> Self {
        let mut message = message.to_string();
        if !message.ends_with('\n') {
            message.push('\n');
        }
        Self {
            identity: git_identity(author),
            time: time.max(0),
            message,
        }
    }

    pub fn object(&self, parent: &str, tree: &str) -> String {
        let Self {
            identity,
            time,
            message,
        } = self;
        format!(
            "tree {tree}\nparent {parent}\nauthor {identity} {time} +0000\ncommitter {identity} {time} +0000\n\n{message}"
        )
    }
}
