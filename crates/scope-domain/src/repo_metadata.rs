use crate::{error::DomainError, repository::access::RepositoryAccessContext};

pub const MAX_REPOSITORY_DESCRIPTION_CHARS: usize = 160;
const MAX_REPOSITORY_WEBSITE_URL_CHARS: usize = 2048;

pub fn update_repo_metadata(
    repo: &mut RepositoryAccessContext,
    description: Option<String>,
    website_url: Option<String>,
) -> Result<bool, DomainError> {
    repo.ensure_member()?;
    let description = optional_text(description);
    let website_url = optional_text(website_url);
    if let Some(description) = &description
        && (description.chars().count() > MAX_REPOSITORY_DESCRIPTION_CHARS
            || description.chars().any(char::is_control)
            || description.contains(['\u{2028}', '\u{2029}']))
    {
        return Err(DomainError::invalid_input(
            "description must be a single line of at most 160 characters",
        ));
    }
    if let Some(website_url) = &website_url {
        let url = url::Url::parse(website_url).map_err(|_| invalid_website_url())?;
        if website_url.chars().count() > MAX_REPOSITORY_WEBSITE_URL_CHARS
            || website_url.chars().any(char::is_whitespace)
            || website_url.chars().any(char::is_control)
            || !website_url.contains("://")
            || !matches!(url.scheme(), "http" | "https")
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(invalid_website_url());
        }
    }
    if repo.record.description == description && repo.record.website_url == website_url {
        return Ok(false);
    }
    repo.record.description = description;
    repo.record.website_url = website_url;
    repo.record.bump_change_version();
    Ok(true)
}

fn optional_text(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn invalid_website_url() -> DomainError {
    DomainError::invalid_input(
        "website_url must be an absolute HTTP or HTTPS URL without credentials, at most 2048 characters",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        account::UserAccount,
        repository::{
            Repository, access::repository_access_for_user_id,
            collaboration::RepositoryMemberPermissions,
        },
        views::{ViewId, Views},
    };

    fn repository_as(
        user_id: &str,
        member: Option<RepositoryMemberPermissions>,
    ) -> RepositoryAccessContext {
        let record = Repository::new(
            &UserAccount {
                id: "owner-id".into(),
                handle: "owner".into(),
                email: "owner@example.com".into(),
                email_verified: true,
            },
            "repo",
            crate::views::ZoneId::public(),
            "repoi_test",
        )
        .unwrap()
        .record;
        let views = Views::builtin();
        RepositoryAccessContext {
            access: repository_access_for_user_id(
                &record.owner_user_id,
                record.lifecycle_state,
                member,
                user_id,
                &views,
            ),
            views,
            record,
        }
    }

    fn repository() -> RepositoryAccessContext {
        repository_as("owner-id", None)
    }

    #[test]
    fn metadata_is_normalized_and_only_changes_bump_the_version() {
        let mut repo = repository();
        assert!(
            update_repo_metadata(
                &mut repo,
                Some("  A useful project  ".into()),
                Some(" https://example.com/docs ".into())
            )
            .unwrap()
        );
        assert_eq!(repo.record.description.as_deref(), Some("A useful project"));
        assert_eq!(
            repo.record.website_url.as_deref(),
            Some("https://example.com/docs")
        );
        assert_eq!(repo.record.change_version, 2);
        assert_eq!(repo.record.content_version, 1, "metadata is not content");
        assert!(
            !update_repo_metadata(
                &mut repo,
                Some("A useful project".into()),
                Some("https://example.com/docs".into())
            )
            .unwrap()
        );
        assert_eq!(repo.record.change_version, 2);
        assert!(update_repo_metadata(&mut repo, Some(" \n ".into()), None).unwrap());
        assert_eq!(repo.record.description, None);
        assert_eq!(repo.record.website_url, None);
    }

    #[test]
    fn invalid_metadata_never_partially_changes_the_repository() {
        let mut repo = repository();
        for website in [
            "javascript:alert(1)",
            "/docs",
            "https:example.com",
            "https://",
            "https://user:pass@example.com",
            "https://exam ple.com",
            "https://example.com/\npath",
        ] {
            assert!(
                update_repo_metadata(
                    &mut repo,
                    Some("New description".into()),
                    Some(website.into())
                )
                .is_err(),
                "{website}"
            );
            assert_eq!(repo.record.description, None);
            assert_eq!(repo.record.change_version, 1);
        }
        for description in [
            "a".repeat(161),
            "two\nlines".into(),
            "two\u{2028}lines".into(),
        ] {
            assert!(update_repo_metadata(&mut repo, Some(description), None).is_err());
        }
        assert!(update_repo_metadata(&mut repo, Some("é".repeat(160)), None).unwrap());
    }

    #[test]
    fn every_member_can_edit_but_an_outsider_cannot() {
        let mut member = repository_as(
            "member-id",
            Some(RepositoryMemberPermissions::read_only(ViewId::private())),
        );
        assert!(update_repo_metadata(&mut member, Some("By a member".into()), None).unwrap());
        assert_eq!(member.record.description.as_deref(), Some("By a member"));

        let mut outsider = repository_as("outsider-id", None);
        assert!(update_repo_metadata(&mut outsider, Some("By an outsider".into()), None).is_err());
        assert_eq!(outsider.record.description, None);
        assert_eq!(outsider.record.change_version, 1);
    }
}
