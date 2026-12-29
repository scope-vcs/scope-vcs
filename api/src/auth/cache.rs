use crate::{auth::clerk::ClerkIdentity, clerk_backend::ClerkOAuthAccessToken};
use scope_domain::account::{UserAccount, handles::normalize_email};
use scope_postgres::db::{AuthInvalidation, AuthInvalidationFeed};
use std::{
    collections::HashMap,
    hash::Hash,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    time::Instant,
};

pub(crate) const AUTH_CACHE_TTL: Duration = Duration::from_secs(15);
const AGENT_TOKEN_CACHE_TTL: Duration = Duration::from_secs(150);
pub(crate) const AGENT_TOKEN_RECHECKS: usize = 8;
const AUTH_CACHE_CAPACITY: usize = 4_096;
const AUTH_CACHE_REVALIDATIONS: usize = 2;

#[derive(Clone)]
pub(crate) struct AuthCache {
    pub(crate) cli_sessions: Arc<TtlMap<String, CachedCliSession>>,
    pub(crate) clerk_users: Arc<TtlMap<ClerkUserKey, Option<UserAccount>>>,
    pub(crate) agent_tokens: Arc<TtlMap<String, CachedAgentToken>>,
    pub(crate) agent_token_rechecks: Arc<Semaphore>,
}

impl Default for AuthCache {
    fn default() -> Self {
        Self {
            cli_sessions: Arc::default(),
            clerk_users: Arc::default(),
            agent_tokens: Arc::new(TtlMap::with_max_ttl(AGENT_TOKEN_CACHE_TTL)),
            agent_token_rechecks: Arc::new(Semaphore::new(AGENT_TOKEN_RECHECKS)),
        }
    }
}

#[derive(Clone)]
pub(crate) struct CachedCliSession {
    pub(crate) session_id: String,
    pub(crate) user: UserAccount,
    pub(crate) valid_until_unix: u64,
}

#[derive(Clone)]
pub(crate) struct CachedAgentToken {
    pub(crate) token: ClerkOAuthAccessToken,
    fresh_until: Instant,
    recheck_at: Arc<Mutex<Instant>>,
}

impl CachedAgentToken {
    pub(crate) fn checked_at(token: ClerkOAuthAccessToken, checked_at: Instant) -> Self {
        let fresh_until = checked_at + AUTH_CACHE_TTL;
        Self {
            token,
            fresh_until,
            recheck_at: Arc::new(Mutex::new(fresh_until)),
        }
    }

    pub(crate) fn is_fresh(&self) -> bool {
        Instant::now() < self.fresh_until
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) enum ClerkUserKey {
    Identity {
        subject: String,
        email: Option<String>,
        email_verified: bool,
    },
    Agent {
        subject: String,
        client_id: String,
    },
}

impl ClerkUserKey {
    pub(crate) fn identity(identity: &ClerkIdentity) -> Self {
        Self::Identity {
            subject: identity.subject.clone(),
            email: identity.email.as_deref().map(normalize_email),
            email_verified: identity.email_verified,
        }
    }

    fn has_email_in(&self, emails: &[String]) -> bool {
        matches!(self, Self::Identity { email: Some(email), .. } if emails.contains(email))
    }
}

impl AuthCache {
    pub(crate) async fn clerk_user<E, Fut>(
        &self,
        key: ClerkUserKey,
        load: impl Fn() -> Fut,
    ) -> Result<Option<UserAccount>, E>
    where
        Fut: Future<Output = Result<Option<UserAccount>, E>>,
    {
        let load = &load;
        self.clerk_users
            .get_or_try_load(
                key,
                |_| true,
                move || async move {
                    let user = load().await?;
                    let ttl = if user.is_some() {
                        AUTH_CACHE_TTL
                    } else {
                        Duration::ZERO
                    };
                    Ok((user, ttl))
                },
            )
            .await
    }

    pub(crate) fn begin_agent_token_recheck(
        &self,
        cached: &CachedAgentToken,
    ) -> Option<OwnedSemaphorePermit> {
        let mut recheck_at = cached
            .recheck_at
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        if now < *recheck_at {
            return None;
        }
        let slot = self.agent_token_rechecks.clone().try_acquire_owned().ok()?;
        *recheck_at = now + AUTH_CACHE_TTL;
        Some(slot)
    }

    pub(crate) fn follow(&self, feed: AuthInvalidationFeed) {
        match feed {
            AuthInvalidationFeed::Subscribed | AuthInvalidationFeed::Unreadable => self.reset(true),
            AuthInvalidationFeed::Unsubscribed => self.reset(false),
            AuthInvalidationFeed::Invalidated(invalidation) => self.invalidate(&invalidation),
        }
    }

    pub(crate) fn reset(&self, caching: bool) {
        self.cli_sessions.reset(caching);
        self.clerk_users.reset(caching);
        self.agent_tokens.reset(caching);
    }

    fn invalidate(&self, invalidation: &AuthInvalidation) {
        match invalidation {
            AuthInvalidation::CliToken { token_hash } => self.cli_sessions.remove(token_hash),
            AuthInvalidation::CliSession { session_id } => self.forget_session(session_id),
            AuthInvalidation::User { user_id, emails } => self.forget_user(user_id, emails),
        }
    }

    pub(crate) fn forget_session(&self, session_id: &str) {
        self.cli_sessions
            .retain(|_, cached| cached.session_id != session_id);
    }

    pub(crate) fn forget_user(&self, user_id: &str, emails: &[String]) {
        self.cli_sessions
            .retain(|_, cached| cached.user.id != user_id);
        self.clerk_users.retain(|key, user| {
            user.as_ref().is_none_or(|user| user.id != user_id) && !key.has_email_in(emails)
        });
    }
}

pub(crate) struct TtlMap<K, V> {
    state: Mutex<TtlState<K, V>>,
    capacity: usize,
    max_ttl: Duration,
}

struct TtlState<K, V> {
    entries: HashMap<K, (V, Instant)>,
    invalidations: u64,
    caching: bool,
}

impl<K, V> Default for TtlMap<K, V> {
    fn default() -> Self {
        Self::with_max_ttl(AUTH_CACHE_TTL)
    }
}

impl<K, V> TtlMap<K, V> {
    fn with_max_ttl(max_ttl: Duration) -> Self {
        Self {
            state: Mutex::new(TtlState {
                entries: HashMap::new(),
                invalidations: 0,
                caching: true,
            }),
            capacity: AUTH_CACHE_CAPACITY,
            max_ttl,
        }
    }

    #[expect(clippy::expect_used)]
    fn state(&self) -> std::sync::MutexGuard<'_, TtlState<K, V>> {
        self.state
            .lock()
            .expect("auth cache holders do not panic, so the lock is never poisoned")
    }
}

impl<K: Clone + Eq + Hash, V: Clone> TtlMap<K, V> {
    pub(crate) async fn get_or_try_load<E, Fut>(
        &self,
        key: K,
        usable: impl FnOnce(&V) -> bool,
        load: impl Fn() -> Fut,
    ) -> Result<V, E>
    where
        Fut: Future<Output = Result<(V, Duration), E>>,
    {
        let mut invalidations = {
            let state = self.state();
            if let Some((value, expires_at)) = state.entries.get(&key)
                && Instant::now() < *expires_at
                && usable(value)
            {
                return Ok(value.clone());
            }
            state.invalidations
        };
        let mut revalidations = 0;
        loop {
            let (value, ttl) = load().await?;
            let mut state = self.state();
            if state.invalidations != invalidations && revalidations < AUTH_CACHE_REVALIDATIONS {
                invalidations = state.invalidations;
                revalidations += 1;
                continue;
            }
            state.entries.remove(&key);
            let ttl = ttl.min(self.max_ttl);
            if state.invalidations == invalidations && state.caching && !ttl.is_zero() {
                let now = Instant::now();
                if state.entries.len() >= self.capacity {
                    state.entries.retain(|_, (_, expires_at)| now < *expires_at);
                }
                if state.entries.len() >= self.capacity
                    && let Some(soonest) = state
                        .entries
                        .iter()
                        .min_by_key(|(_, (_, expires_at))| *expires_at)
                        .map(|(key, _)| key.clone())
                {
                    state.entries.remove(&soonest);
                }
                state.entries.insert(key, (value.clone(), now + ttl));
            }
            return Ok(value);
        }
    }

    pub(crate) fn retain(&self, mut keep: impl FnMut(&K, &V) -> bool) {
        let mut state = self.state();
        state.invalidations += 1;
        state.entries.retain(|key, (value, _)| keep(key, value));
    }

    pub(crate) fn remove(&self, key: &K) {
        let mut state = self.state();
        state.invalidations += 1;
        state.entries.remove(key);
    }

    pub(crate) fn remove_known(&self, key: &K) {
        let mut state = self.state();
        if state.entries.remove(key).is_some() {
            state.invalidations += 1;
        }
    }

    fn reset(&self, caching: bool) {
        let mut state = self.state();
        state.invalidations += 1;
        state.entries.clear();
        state.caching = caching;
    }
}

#[cfg(test)]
mod tests {
    use super::TtlMap;
    use std::{
        convert::Infallible,
        sync::atomic::{AtomicU32, Ordering},
        time::Duration,
    };

    async fn load(map: &TtlMap<u8, u32>, key: u8, value: u32, ttl: Duration) -> u32 {
        map.get_or_try_load(
            key,
            |_| true,
            || async { Ok::<_, Infallible>((value, ttl)) },
        )
        .await
        .unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn unusable_entries_and_failed_loads_are_never_served() {
        let map = TtlMap::default();
        load(&map, 1, 10, Duration::MAX).await;
        let reloaded = map
            .get_or_try_load(
                1,
                |value| *value != 10,
                || async { Ok::<_, Infallible>((11, Duration::MAX)) },
            )
            .await;
        assert_eq!(reloaded, Ok(11));
        let failed = map
            .get_or_try_load(2, |_| true, || async { Err::<(u32, Duration), _>("down") })
            .await;
        assert_eq!(failed, Err("down"));
        assert_eq!(load(&map, 2, 20, Duration::MAX).await, 20);
    }

    #[tokio::test(start_paused = true)]
    async fn a_load_that_races_an_invalidation_answers_with_a_fresh_load() {
        let map = TtlMap::default();
        let loads = AtomicU32::new(0);
        let (racing, counted) = (&map, &loads);
        let revoked = map
            .get_or_try_load(
                1,
                |_| true,
                move || async move {
                    if counted.fetch_add(1, Ordering::SeqCst) == 0 {
                        racing.remove(&1);
                        return Ok((10, Duration::MAX));
                    }
                    Err("revoked")
                },
            )
            .await;
        assert_eq!(revoked, Err("revoked"));
        assert_eq!(loads.load(Ordering::SeqCst), 2);

        let revalidated = map
            .get_or_try_load(
                1,
                |_| true,
                move || async move {
                    let load = counted.fetch_add(1, Ordering::SeqCst);
                    if load == 2 {
                        racing.remove(&1);
                    }
                    Ok::<_, Infallible>((load, Duration::MAX))
                },
            )
            .await;
        assert_eq!(revalidated, Ok(3));
        assert_eq!(load(&map, 1, 99, Duration::MAX).await, 3);
    }
}
