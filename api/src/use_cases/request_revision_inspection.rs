use scope_domain::{history::FileChangeKind, requests::FileLineChanges, views::ZoneId};

#[derive(Debug)]
pub(crate) struct InspectedRequestChange {
    pub(crate) file: RequestChange,
    pub(crate) lines: FileLineChanges,
}

#[derive(Debug)]
pub(crate) struct RequestChange {
    pub(crate) path: String,
    pub(crate) old_path: Option<String>,
    pub(crate) kind: FileChangeKind,
    pub(crate) old_mode: Option<String>,
    pub(crate) new_mode: Option<String>,
    pub(crate) old_oid: Option<String>,
    pub(crate) new_oid: Option<String>,
    pub(crate) label: ZoneId,
}
