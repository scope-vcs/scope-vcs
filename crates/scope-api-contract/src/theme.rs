contract_types! {
    pub struct ThemeResponse {
        pub version: u64,
        pub theme: Option<String>,
    }

    #[serde(deny_unknown_fields)]
    pub struct PublishTheme {
        pub expected_version: u64,
        #[serde(deserialize_with = "serde::Deserialize::deserialize")]
        pub theme: Option<String>,
    }
}
