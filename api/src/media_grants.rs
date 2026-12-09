use crate::{config::non_empty_env, error::ApiError};
use axum::http::HeaderMap;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::{Hmac, KeyInit, Mac};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use scope_api_contract::attachments::{
    RequestAttachmentMediaTarget, RequestAttachmentUploadGrantClaims,
};
use scope_service_runtime::{
    grants::{BearerError, bearer_token},
    http::ServiceError,
};
use sha2::Sha256;
use std::sync::Arc;

type HmacSha256 = Hmac<Sha256>;

const MEDIA_GRANT_LIFETIME_SECONDS: u64 = 300;
const UPLOAD_GRANT_PREFIX: &str = "smu1.";
const UPLOAD_GRANT_KEY_CONTEXT: &[u8] = b"scope/request-media-upload-grant/v1";
const MEDIA_CACHE_KEY_CONTEXT: &[u8] = b"scope/request-media-cache-key/v1";
const ANONYMOUS_CACHE_SUBJECT: &str = "anonymous";
const MEDIA_CACHE_KEY_PREFIX_BYTES: usize = 16;

#[derive(Clone)]
pub(crate) struct MediaTokenSigner {
    upload_grant_key: Arc<[u8]>,
    cache_key: Arc<[u8]>,
}

impl MediaTokenSigner {
    pub(crate) fn derive(root_key: &[u8]) -> anyhow::Result<Self> {
        Ok(Self {
            upload_grant_key: derive_subkey(root_key, UPLOAD_GRANT_KEY_CONTEXT)?,
            cache_key: derive_subkey(root_key, MEDIA_CACHE_KEY_CONTEXT)?,
        })
    }

    pub(crate) fn sign_upload_grant(
        &self,
        claims: &RequestAttachmentUploadGrantClaims,
    ) -> Result<String, ApiError> {
        let payload =
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims).map_err(ApiError::internal)?);
        let signature =
            sign_hmac(&self.upload_grant_key, payload.as_bytes()).map_err(ApiError::internal)?;
        Ok(format!(
            "{UPLOAD_GRANT_PREFIX}{payload}.{}",
            URL_SAFE_NO_PAD.encode(signature)
        ))
    }

    pub(crate) fn verify_upload_grant(
        &self,
        headers: &HeaderMap,
        upload_id: &str,
        now_unix: u64,
    ) -> Result<RequestAttachmentUploadGrantClaims, ServiceError> {
        let token = bearer_token(headers).map_err(|error| match error {
            BearerError::Missing => ServiceError::unauthorized("media upload grant is required"),
            BearerError::Malformed => ServiceError::unauthorized("media upload grant is malformed"),
        })?;
        let Some(rest) = token.strip_prefix(UPLOAD_GRANT_PREFIX) else {
            return Err(ServiceError::unauthorized("media upload grant is invalid"));
        };
        let Some((payload, encoded_sig)) = rest.split_once('.') else {
            return Err(ServiceError::unauthorized("media upload grant is invalid"));
        };
        if encoded_sig.contains('.') {
            return Err(ServiceError::unauthorized("media upload grant is invalid"));
        }
        let signature = URL_SAFE_NO_PAD
            .decode(encoded_sig)
            .map_err(|_| ServiceError::unauthorized("media upload grant is invalid"))?;
        let mut mac = HmacSha256::new_from_slice(&self.upload_grant_key)
            .map_err(|_| ServiceError::internal("media upload grant verifier failed"))?;
        mac.update(payload.as_bytes());
        mac.verify_slice(&signature)
            .map_err(|_| ServiceError::unauthorized("media upload grant is invalid"))?;
        let bytes = URL_SAFE_NO_PAD
            .decode(payload)
            .map_err(|_| ServiceError::unauthorized("media upload grant is invalid"))?;
        let claims: RequestAttachmentUploadGrantClaims = serde_json::from_slice(&bytes)
            .map_err(|_| ServiceError::unauthorized("media upload grant is invalid"))?;
        if claims.attachment_id.is_empty()
            || !claims.allows_part(upload_id, &claims.attachment_id, now_unix)
        {
            return Err(ServiceError::unauthorized(
                "media upload grant is expired or targets another upload",
            ));
        }
        Ok(claims)
    }

    pub(crate) fn media_cache_key(&self, viewer_user_id: Option<&str>) -> String {
        let subject = match viewer_user_id {
            Some(user_id) => format!("user:{user_id}"),
            None => ANONYMOUS_CACHE_SUBJECT.to_string(),
        };
        #[expect(clippy::expect_used)]
        let tag = sign_hmac(&self.cache_key, subject.as_bytes())
            .expect("derived HMAC-SHA256 subkey is always valid");
        URL_SAFE_NO_PAD.encode(&tag[..MEDIA_CACHE_KEY_PREFIX_BYTES])
    }

    pub(crate) fn verify_media_cache_key(
        &self,
        viewer_user_id: Option<&str>,
        provided: &str,
    ) -> bool {
        let expected = self.media_cache_key(viewer_user_id);
        let expected_bytes = expected.as_bytes();
        let provided_bytes = provided.as_bytes();
        if expected_bytes.len() != provided_bytes.len() {
            return false;
        }
        let mut diff = 0_u8;
        for (&left, &right) in expected_bytes.iter().zip(provided_bytes.iter()) {
            diff |= left ^ right;
        }
        diff == 0
    }
}

fn derive_subkey(root_key: &[u8], context: &[u8]) -> anyhow::Result<Arc<[u8]>> {
    let mut mac = HmacSha256::new_from_slice(root_key)?;
    mac.update(context);
    Ok(Arc::from(mac.finalize().into_bytes().to_vec()))
}

fn sign_hmac(key: &[u8], payload: &[u8]) -> Result<[u8; 32], hmac::digest::InvalidLength> {
    let mut mac = HmacSha256::new_from_slice(key)?;
    mac.update(payload);
    Ok(mac.finalize().into_bytes().into())
}

#[cfg(any(test, feature = "local-dev"))]
const TEST_PRIVATE_KEY: &str = "-----BEGIN PRIVATE KEY-----\nMC4CAQAwBQYDK2VwBCIEIGrD/e7uKYqSY4twDEsRfMMuLSrODf14dpTiTK6K1YI0\n-----END PRIVATE KEY-----\n";

#[cfg(test)]
pub(crate) const TEST_PUBLIC_KEY: &str = "-----BEGIN PUBLIC KEY-----\nMCowBQYDK2VwAyEA2+Jj2UvNCvQiUPNYRgSi0cJSPiJI6Rs6D0UTeEpQVj8=\n-----END PUBLIC KEY-----\n";

#[derive(Clone)]
pub(crate) struct MediaGrantIssuer {
    endpoint: Arc<str>,
    signing_key: Arc<EncodingKey>,
}

fn required_env(name: &str) -> anyhow::Result<String> {
    non_empty_env(name).ok_or_else(|| anyhow::anyhow!("{name} is required"))
}

impl MediaGrantIssuer {
    pub(crate) fn from_env() -> anyhow::Result<Self> {
        Self::new(
            required_env("SCOPE_MEDIA_PUBLIC_URL")?,
            required_env("SCOPE_MEDIA_GRANT_PRIVATE_KEY")?,
        )
    }

    fn new(endpoint: String, private_key_pem: String) -> anyhow::Result<Self> {
        let endpoint = scope_service_runtime::http::ServiceEndpoint::parse_origin(&endpoint)
            .map_err(|error| anyhow::anyhow!("SCOPE_MEDIA_PUBLIC_URL: {error}"))?;
        Ok(Self {
            endpoint: Arc::from(endpoint.as_str()),
            signing_key: Arc::new(EncodingKey::from_ed_pem(private_key_pem.as_bytes())?),
        })
    }

    pub(crate) fn sign(&self, claims: &impl serde::Serialize) -> anyhow::Result<String> {
        Ok(encode(
            &Header::new(Algorithm::EdDSA),
            claims,
            &self.signing_key,
        )?)
    }

    pub(crate) fn endpoint(&self) -> &str {
        &self.endpoint
    }

    pub(crate) fn media_url(
        &self,
        attachment_id: &str,
        target: &RequestAttachmentMediaTarget,
        token: &str,
    ) -> anyhow::Result<String> {
        let mut url = url::Url::parse(self.endpoint())?;
        {
            let mut segments = url
                .path_segments_mut()
                .map_err(|()| anyhow::anyhow!("media URL cannot contain path segments"))?;
            segments.extend(["v1", "attachments", attachment_id]);
            match target {
                RequestAttachmentMediaTarget::Original => {
                    segments.push("original");
                }
                RequestAttachmentMediaTarget::Derivative { derivative_id } => {
                    segments.extend(["derivatives", derivative_id]);
                }
            }
        }
        url.query_pairs_mut().append_pair("grant", token);
        Ok(url.to_string())
    }

    #[cfg(any(test, feature = "local-dev"))]
    #[expect(clippy::expect_used)]
    pub(crate) fn test() -> Self {
        Self::new("http://127.0.0.1:8083".into(), TEST_PRIVATE_KEY.into())
            .expect("the bundled test media grant key is a valid Ed25519 key")
    }

    #[cfg(feature = "local-dev")]
    pub(crate) fn local() -> anyhow::Result<Self> {
        match (
            crate::config::non_empty_env("SCOPE_MEDIA_PUBLIC_URL"),
            crate::config::non_empty_env("SCOPE_MEDIA_GRANT_PRIVATE_KEY"),
        ) {
            (Some(endpoint), Some(key)) => Self::new(endpoint, key),
            (None, None) => Ok(Self::test()),
            _ => anyhow::bail!("local media configuration requires both URL and signing key"),
        }
    }
}

pub(crate) fn media_grant_expires_at(now: u64) -> anyhow::Result<u64> {
    now.checked_add(MEDIA_GRANT_LIFETIME_SECONDS)
        .ok_or_else(|| anyhow::anyhow!("media grant expiry overflow"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode};
    use scope_api_contract::attachments::RequestAttachmentUploadGrantClaims;

    #[test]
    fn upload_grant_preserves_exact_attachment_and_viewer_scope() {
        let issuer = MediaGrantIssuer::test();
        let claims = RequestAttachmentUploadGrantClaims {
            attachment_id: "attachment-a".into(),
            repository_id: "repo-a".into(),
            request_id: "request-a".into(),
            uploader_user_id: "uploader-a".into(),
            upload_id: "upload-a".into(),
            expires_at_unix: media_grant_expires_at(10).unwrap(),
        };
        let token = issuer.sign(&claims).unwrap();
        let mut validation = Validation::new(Algorithm::EdDSA);
        validation.required_spec_claims.clear();
        validation.validate_exp = false;
        let decoded = decode::<RequestAttachmentUploadGrantClaims>(
            &token,
            &DecodingKey::from_ed_pem(TEST_PUBLIC_KEY.as_bytes()).unwrap(),
            &validation,
        )
        .unwrap()
        .claims;
        assert_eq!(decoded.attachment_id, "attachment-a");
        assert_eq!(decoded.uploader_user_id, "uploader-a");
        assert_eq!(decoded.upload_id, "upload-a");
        assert_eq!(decoded.expires_at_unix, 310);
    }

    #[test]
    fn media_paths_cannot_turn_ids_into_query_or_path_injection() {
        let issuer = MediaGrantIssuer::test();
        let url = issuer
            .media_url(
                "attachment/a?b",
                &RequestAttachmentMediaTarget::Derivative {
                    derivative_id: "preview/a".into(),
                },
                "signed-token",
            )
            .unwrap();
        assert_eq!(
            url,
            "http://127.0.0.1:8083/v1/attachments/attachment%2Fa%3Fb/derivatives/preview%2Fa?grant=signed-token"
        );
    }

    #[test]
    fn hmac_upload_grants_enforce_signature_target_and_expiry() {
        use axum::http::{HeaderValue, header::AUTHORIZATION};

        let signer = MediaTokenSigner::derive(&[7_u8; 32]).unwrap();
        let claims = RequestAttachmentUploadGrantClaims {
            attachment_id: "att_1".into(),
            repository_id: "repo_1".into(),
            request_id: "req_1".into(),
            uploader_user_id: "user_1".into(),
            upload_id: "upload_1".into(),
            expires_at_unix: 100,
        };
        let token = signer.sign_upload_grant(&claims).unwrap();
        assert!(token.starts_with(UPLOAD_GRANT_PREFIX));

        let mut headers = HeaderMap::new();
        headers.insert(
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
        );
        assert_eq!(
            signer
                .verify_upload_grant(&headers, "upload_1", 99)
                .unwrap(),
            claims
        );
        assert!(
            signer
                .verify_upload_grant(&headers, "upload_2", 99)
                .is_err()
        );
        assert!(
            signer
                .verify_upload_grant(&headers, "upload_1", 100)
                .is_err()
        );

        let mut tampered = token.clone();
        tampered.push('A');
        headers.insert(
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {tampered}")).unwrap(),
        );
        assert!(
            signer
                .verify_upload_grant(&headers, "upload_1", 99)
                .is_err()
        );

        let other_signer = MediaTokenSigner::derive(&[8_u8; 32]).unwrap();
        headers.insert(
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
        );
        assert!(
            other_signer
                .verify_upload_grant(&headers, "upload_1", 99)
                .is_err()
        );
    }

    #[test]
    fn media_cache_keys_are_deterministic_and_partitioned_by_viewer() {
        let signer = MediaTokenSigner::derive(&[7_u8; 32]).unwrap();
        let alice = signer.media_cache_key(Some("user_alice"));
        let bob = signer.media_cache_key(Some("user_bob"));
        let anon = signer.media_cache_key(None);
        let literal_anon = signer.media_cache_key(Some("anonymous"));

        assert_eq!(alice.len(), 22);
        assert_eq!(alice, signer.media_cache_key(Some("user_alice")));
        assert_ne!(alice, bob);
        assert_ne!(alice, anon);
        assert_ne!(anon, literal_anon);

        assert!(signer.verify_media_cache_key(Some("user_alice"), &alice));
        assert!(!signer.verify_media_cache_key(Some("user_bob"), &alice));
        assert!(!signer.verify_media_cache_key(None, &alice));
        assert!(signer.verify_media_cache_key(None, &anon));
    }
}
