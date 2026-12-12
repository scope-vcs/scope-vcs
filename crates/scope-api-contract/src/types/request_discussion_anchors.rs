use crate::RequestDiffSide;

contract_types! {
    pub struct RequestDiscussionAnchor {
        pub revision_id: String,
        pub revision_position: u64,
        pub commit_oid: Option<String>,
        pub path: Option<String>,
        pub lines: Option<RequestDiscussionLineRange>,
        pub latest: Option<RequestDiscussionLatestPosition>,
    }

    pub struct RequestDiscussionAnchorInput {
        pub revision_id: String,
        pub commit_oid: Option<String>,
        pub path: Option<String>,
        pub lines: Option<RequestDiscussionLineRange>,
    }

    #[derive(Copy, Eq, PartialEq)]
    pub struct RequestDiscussionLineRange {
        pub side: RequestDiffSide,
        pub start_line: u32,
        pub end_line: u32,
    }

    #[derive(Eq, PartialEq)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    #[cfg_attr(feature = "ts", ts(tag = "kind", rename_all = "snake_case"))]
    pub enum RequestDiscussionLatestPosition {
        Mapped {
            revision_id: String,
            start_line: u32,
            end_line: u32,
        },
        Outdated {
            revision_id: String,
        },
    }
}
