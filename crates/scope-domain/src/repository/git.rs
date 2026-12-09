pub const EMPTY_GIT_OID: &str = "0000000000000000000000000000000000000000";

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RequestPackScope {
    Full,
    View(crate::views::ViewId),
}

impl RequestPackScope {
    pub fn view(&self) -> Option<&crate::views::ViewId> {
        match self {
            Self::Full => None,
            Self::View(view) => Some(view),
        }
    }
}
