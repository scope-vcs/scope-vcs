#[derive(Clone, Debug)]
pub struct ExpectedRequestAutoMerge {
    pub intent_id: String,
    pub revision_id: String,
    pub head_oid: String,
    pub claim_token: String,
    pub fulfilled_event_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpectedRequestMergeEvidence {
    pub revision_id: String,
    pub base_version: u64,
    pub evaluation: Option<ExpectedRequestCheckEvaluation>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpectedRequestCheckEvaluation {
    pub evaluation_id: String,
    pub tested_oid: String,
    pub github: Option<ExpectedGitHubCheckRead>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpectedGitHubCheckRead {
    pub github_repository_id: u64,
    pub applied_read: u64,
}
