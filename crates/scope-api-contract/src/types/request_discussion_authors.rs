use crate::GitHubAccountType;

contract_types! {
    #[derive(Eq, PartialEq)]
    pub struct GitHubAccountResponse {
        pub github_user_id: u64,
        pub login: String,
        pub account_type: GitHubAccountType,
        pub avatar_url: Option<String>,
    }

    #[derive(Eq, PartialEq)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    #[cfg_attr(feature = "ts", ts(tag = "kind", rename_all = "snake_case"))]
    pub enum RequestDiscussionAuthorResponse {
        User {
            id: String,
            handle: String,
        },
        #[serde(rename = "github")]
        #[cfg_attr(feature = "ts", ts(rename = "github"))]
        GitHub {
            account: GitHubAccountResponse,
            source_url: String,
        },
    }

    #[derive(Eq, PartialEq)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    #[cfg_attr(feature = "ts", ts(tag = "kind", rename_all = "snake_case"))]
    pub enum RequestDiscussionResolverResponse {
        User {
            id: String,
            handle: String,
        },
        #[serde(rename = "github")]
        #[cfg_attr(feature = "ts", ts(rename = "github"))]
        GitHub {
            account: GitHubAccountResponse,
        },
    }
}
