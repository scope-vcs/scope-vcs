use crate::{auth::clerk::ClerkIdentity, clerk_backend::ClerkOAuthAccessToken};
use scope_domain::account::{UserAccount, handles::normalize_email};
use scope_postgres::db::{AuthInvalidation, AuthInvalidationFeed};
use std::{
    collections::HashMap,
    hash::Hash,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::Instant;

pub(crate) const AUTH_CACHE_TTL: Duration = Duration::from_secs(15);
const AUTH_CACHE_CAPACITY: usize = 4_096;
const AUTH_CACHE_REVALIDATIONS: usize = 2;

#[derive(Clone, Default)]
pub(crate) struct AuthCache {
    pub(crate) cli_sessions: Arc<TtlMap<String, CachedCliSession>>,
    pub(crate) clerk_users: Arc<TtlMap<ClerkUserKey, Option<UserAccount>>>,
    pub(crate) agent_tokens: Arc<TtlMap<String, ClerkOAuthAccessToken>>,
}

#[derive(Clone)]
pub(crate) struct CachedCliSession {
    pub(crate) session_id: String,
    pub(crate) user: UserAccount,
    pub(crate) valid_until_unix: u64,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) enum ClerkUserKey {
    Identity {
        subject: String,
        email: Option<String>,
        email_verified: bool,
    },
    Subject(String),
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

    #[cfg(test)]
    pub(crate) fn caching(&self) -> bool {
        self.cli_sessions.state().caching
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
}

struct TtlState<K, V> {
    entries: HashMap<K, (V, Instant)>,
    invalidations: u64,
    caching: bool,
}

impl<K, V> Default for TtlMap<K, V> {
    fn default() -> Self {
        Self::with_capacity(AUTH_CACHE_CAPACITY)
    }
}

impl<K, V> TtlMap<K, V> {
    fn with_capacity(capacity: usize) -> Self {
        Self {
            state: Mutex::new(TtlState {
                entries: HashMap::new(),
                invalidations: 0,
                caching: true,
            }),
            capacity,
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
            let mut state = self.state();
            if let Some((value, expires_at)) = state.entries.get(&key)
                && Instant::now() < *expires_at
                && usable(value)
            {
                return Ok(value.clone());
            }
            state.entries.remove(&key);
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
            let ttl = ttl.min(AUTH_CACHE_TTL);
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

    fn reset(&self, caching: bool) {
        let mut state = self.state();
        state.invalidations += 1;
        state.entries.clear();
        state.caching = caching;
    }
}

#[cfg(test)]
mod tests {
    use super::{AUTH_CACHE_TTL, TtlMap};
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
    async fn entries_live_for_the_shorter_of_their_cap_and_the_cache_ttl() {
        let map = TtlMap::default();
        assert_eq!(load(&map, 1, 10, Duration::MAX).await, 10);
        assert_eq!(load(&map, 2, 20, Duration::from_secs(5)).await, 20);
        assert_eq!(load(&map, 3, 30, Duration::ZERO).await, 30);
        tokio::time::advance(Duration::from_secs(5)).await;
        assert_eq!(load(&map, 1, 11, Duration::MAX).await, 10);
        assert_eq!(load(&map, 2, 21, Duration::MAX).await, 21);
        assert_eq!(load(&map, 3, 31, Duration::MAX).await, 31);
        tokio::time::advance(AUTH_CACHE_TTL - Duration::from_secs(5)).await;
        assert_eq!(load(&map, 1, 12, Duration::MAX).await, 12);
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

    #[tokio::test(start_paused = true)]
    async fn a_load_that_keeps_racing_invalidations_answers_its_last_load_uncached() {
        let map = TtlMap::default();
        let loads = AtomicU32::new(0);
        let (racing, counted) = (&map, &loads);
        let loaded = map
            .get_or_try_load(
                1,
                |_| true,
                move || async move {
                    racing.remove(&1);
                    Ok::<_, Infallible>((counted.fetch_add(1, Ordering::SeqCst), Duration::MAX))
                },
            )
            .await;
        assert_eq!(loaded, Ok(2));
        assert_eq!(load(&map, 1, 99, Duration::MAX).await, 99);
    }

    #[tokio::test(start_paused = true)]
    async fn a_reset_clears_entries_and_decides_whether_new_loads_are_kept() {
        let map = TtlMap::default();
        load(&map, 1, 10, Duration::MAX).await;
        map.reset(false);
        assert_eq!(load(&map, 1, 11, Duration::MAX).await, 11);
        assert_eq!(load(&map, 1, 12, Duration::MAX).await, 12);
        map.reset(true);
        assert_eq!(load(&map, 1, 13, Duration::MAX).await, 13);
        assert_eq!(load(&map, 1, 14, Duration::MAX).await, 13);
    }

    #[tokio::test(start_paused = true)]
    async fn a_full_cache_evicts_the_entry_closest_to_expiry() {
        let map = TtlMap::with_capacity(2);
        load(&map, 1, 10, Duration::from_secs(1)).await;
        load(&map, 2, 20, Duration::MAX).await;
        load(&map, 3, 30, Duration::MAX).await;
        assert_eq!(load(&map, 2, 21, Duration::MAX).await, 20);
        assert_eq!(load(&map, 1, 11, Duration::MAX).await, 11);
    }
}
