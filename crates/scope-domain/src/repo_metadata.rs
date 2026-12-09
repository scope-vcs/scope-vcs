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
