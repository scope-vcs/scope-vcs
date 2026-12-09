use crate::error::ApiError;
use axum::http::HeaderMap;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::{Hmac, KeyInit, Mac};
use scope_api_contract::attachments::RequestAttachmentUploadGrantClaims;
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

pub(crate) fn media_grant_expires_at(now: u64) -> anyhow::Result<u64> {
    now.checked_add(MEDIA_GRANT_LIFETIME_SECONDS)
        .ok_or_else(|| anyhow::anyhow!("media grant expiry overflow"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use scope_api_contract::attachments::RequestAttachmentUploadGrantClaims;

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
