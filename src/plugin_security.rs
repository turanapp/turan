//! Volatile plugin sessions. Invalidation is atomic even while a child is busy.
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use zeroize::Zeroize;

pub const MAX_SESSION_SECONDS: u64 = 30 * 24 * 60 * 60;

static EPOCH: AtomicU64 = AtomicU64::new(0);
static LOCKED: AtomicBool = AtomicBool::new(false);
static MIGRATED: AtomicBool = AtomicBool::new(false);
static OBSERVED: AtomicBool = AtomicBool::new(false);
static SESSIONS: OnceLock<Mutex<Vec<Weak<Session>>>> = OnceLock::new();

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(pub String);
impl Drop for Secret {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

pub fn wipe_json(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::String(s) => s.zeroize(),
        serde_json::Value::Array(a) => a.iter_mut().for_each(wipe_json),
        serde_json::Value::Object(m) => m.values_mut().for_each(wipe_json),
        _ => {}
    }
}
#[derive(Serialize, Deserialize)]
#[serde(transparent)]
pub struct JsonSecret(pub serde_json::Value);
impl Drop for JsonSecret {
    fn drop(&mut self) {
        wipe_json(&mut self.0);
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Update {
    pub data: Secret,
    pub ttl_seconds: u64,
    pub expires_at: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthKind {
    TwoFactor,
    DeviceVerification,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct AuthInfo {
    pub id: u64,
    pub kind: AuthKind,
}
struct AuthPrompt {
    info: AuthInfo,
    generation: u64,
    epoch: u64,
    reply: std::sync::mpsc::Sender<Secret>,
}
pub struct AuthCleanup(pub Arc<Session>);
impl Drop for AuthCleanup {
    fn drop(&mut self) {
        self.0.clear_auth();
    }
}

pub struct Stored {
    pub data: Secret,
    deadline: Instant,
    generation: u64,
    epoch: u64,
}
#[derive(Default)]
pub struct Session {
    pub state: Mutex<Option<Stored>>,
    pub(crate) scratch: Mutex<Option<(u64, u64, crate::plugin_scratch::Scratch)>>,
    generation: AtomicU64,
    auth_serial: AtomicU64,
    auth: Mutex<Option<AuthPrompt>>,
}
impl Session {
    pub fn new() -> Arc<Self> {
        let session = Arc::new(Self::default());
        SESSIONS
            .get_or_init(Default::default)
            .lock()
            .unwrap()
            .push(Arc::downgrade(&session));
        session
    }
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }
    pub fn invalidate(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.clear_auth();
        self.clear_scratch();
        if let Ok(mut state) = self.state.try_lock() {
            *state = None;
        }
    }
    pub(crate) fn clear_scratch(&self) {
        if let Ok(mut pool) = self.scratch.try_lock() {
            if let Some((_, _, scratch)) = pool.take() {
                // Detaching a disk must not block the UI/security observer.
                std::thread::spawn(move || drop(scratch));
            }
        }
    }
    pub fn clear_auth(&self) {
        if let Ok(mut auth) = self.auth.lock() {
            *auth = None;
        }
    }
    pub fn auth_info(&self) -> Option<AuthInfo> {
        self.auth
            .lock()
            .ok()?
            .as_ref()
            .filter(|a| a.generation == self.generation() && a.epoch == epoch() && !locked())
            .map(|a| a.info)
    }
    pub fn begin_auth(
        &self,
        kind: AuthKind,
        generation: u64,
        epoch: u64,
    ) -> Result<std::sync::mpsc::Receiver<Secret>, String> {
        self.begin_auth_at(
            kind,
            generation,
            epoch,
            crate::plugin_security::epoch(),
            locked(),
        )
    }
    fn begin_auth_at(
        &self,
        kind: AuthKind,
        generation: u64,
        epoch: u64,
        current_epoch: u64,
        is_locked: bool,
    ) -> Result<std::sync::mpsc::Receiver<Secret>, String> {
        if self.generation() != generation || current_epoch != epoch || is_locked {
            return Err("Authentication was invalidated.".into());
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let id = self.auth_serial.fetch_add(1, Ordering::SeqCst) + 1;
        let mut auth = self
            .auth
            .lock()
            .map_err(|_| "Authentication unavailable.")?;
        if auth.is_some() {
            return Err("Duplicate authentication challenge.".into());
        }
        *auth = Some(AuthPrompt {
            info: AuthInfo { id, kind },
            generation,
            epoch,
            reply: tx,
        });
        Ok(rx)
    }
    pub fn answer_auth(&self, id: u64, value: String) -> Result<(), String> {
        self.answer_auth_at(id, value, epoch(), locked())
    }
    fn answer_auth_at(
        &self,
        id: u64,
        value: String,
        current_epoch: u64,
        is_locked: bool,
    ) -> Result<(), String> {
        let value = value.trim();
        if value.is_empty() || value.len() > 512 || value.chars().any(char::is_control) {
            return Err("Enter a valid verification code.".into());
        }
        let mut auth = self
            .auth
            .lock()
            .map_err(|_| "Authentication unavailable.")?;
        let valid = auth.as_ref().is_some_and(|a| {
            a.info.id == id
                && a.generation == self.generation()
                && a.epoch == current_epoch
                && !is_locked
        });
        if !valid {
            return Err("Verification request expired. Sign in again.".into());
        }
        let prompt = auth.take().ok_or("Verification request expired.")?;
        prompt
            .reply
            .send(Secret(value.to_owned()))
            .map_err(|_| "Verification request expired.".into())
    }
    pub fn read(&self, state: &mut Option<Stored>) -> Option<Secret> {
        self.read_at(state, Instant::now(), epoch(), locked())
    }
    fn read_at(
        &self,
        state: &mut Option<Stored>,
        now: Instant,
        epoch: u64,
        locked: bool,
    ) -> Option<Secret> {
        if state.as_ref().is_some_and(|s| {
            now >= s.deadline || s.generation != self.generation() || s.epoch != epoch || locked
        }) {
            *state = None;
        }
        state.as_ref().map(|s| s.data.clone())
    }
    pub fn commit(
        &self,
        state: &mut Option<Stored>,
        update: Option<Update>,
        prior_deadline: Option<Instant>,
        is_unlock: bool,
        started: Instant,
        generation: u64,
        epoch: u64,
    ) -> Result<(), String> {
        let Some(update) = update else {
            *state = None;
            self.generation.fetch_add(1, Ordering::SeqCst);
            return Ok(());
        };
        if update.ttl_seconds == 0
            || update.ttl_seconds > MAX_SESSION_SECONDS
            || update.data.0.len() > 8 * 1024 * 1024
        {
            *state = None;
            return Err("Invalid volatile session response.".into());
        }
        if !is_unlock && prior_deadline.is_none() {
            *state = None;
            return Err("Only an explicit unlock may create a session.".into());
        }
        let wall_now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| "System clock unavailable.")?
            .as_secs();
        let wall_remaining = update
            .expires_at
            .saturating_sub(wall_now)
            .min(MAX_SESSION_SECONDS);
        let requested = (Instant::now()
            + Duration::from_secs(update.ttl_seconds.min(wall_remaining)))
        .min(started + Duration::from_secs(MAX_SESSION_SECONDS));
        let deadline = if is_unlock {
            requested
        } else {
            prior_deadline
                .map(|d| d.min(requested))
                .unwrap_or(requested)
        };
        if Instant::now() >= deadline {
            *state = None;
            return Err("Vault session expired.".into());
        }
        *state = Some(Stored {
            data: update.data,
            deadline,
            generation,
            epoch,
        });
        Ok(())
    }
    pub fn grant(
        self: &Arc<Self>,
        text: String,
        expected_epoch: u64,
    ) -> Result<GrantedSecret, String> {
        let mut state = self.state.lock().map_err(|_| "Session unavailable.")?;
        let value = self.read(&mut state).ok_or("Vault session expired.")?;
        drop(value);
        let stored = state.as_ref().ok_or("Vault locked.")?;
        Ok(GrantedSecret {
            text: Secret(text),
            epoch: expected_epoch,
            deadline: stored.deadline,
            lease: Some((Arc::downgrade(self), stored.generation)),
        })
    }
    pub fn deadline(state: &Option<Stored>) -> Option<Instant> {
        state.as_ref().map(|s| s.deadline)
    }
}
pub fn epoch() -> u64 {
    EPOCH.load(Ordering::SeqCst)
}
pub fn locked() -> bool {
    LOCKED.load(Ordering::SeqCst)
}
pub fn available() -> bool {
    OBSERVED.load(Ordering::SeqCst) && MIGRATED.load(Ordering::SeqCst)
}
pub fn migration_complete() {
    MIGRATED.store(true, Ordering::SeqCst);
}
pub fn invalidate_all() {
    EPOCH.fetch_add(1, Ordering::SeqCst);
    let mut sessions = SESSIONS.get_or_init(Default::default).lock().unwrap();
    sessions.retain(|s| {
        if let Some(s) = s.upgrade() {
            s.invalidate();
            true
        } else {
            false
        }
    });
}
pub fn system_event(locked: bool) {
    LOCKED.store(locked, Ordering::SeqCst);
    invalidate_all();
}
pub fn sweep() {
    let mut sessions = SESSIONS.get_or_init(Default::default).lock().unwrap();
    sessions.retain(|s| {
        if let Some(s) = s.upgrade() {
            if let Ok(mut state) = s.state.try_lock() {
                if state.as_ref().is_some_and(|v| {
                    Instant::now() >= v.deadline
                        || v.generation != s.generation()
                        || v.epoch != epoch()
                        || locked()
                }) {
                    *state = None;
                }
                if state.is_none() {
                    s.clear_scratch();
                }
            }
            true
        } else {
            false
        }
    });
}

// Retain notification tokens for the app lifetime; callbacks never capture App
// or touch the UI from a system notification thread.
pub fn install() {
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::ProtocolObject;
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::NSObjectProtocol;
    use objc2_foundation::{NSDistributedNotificationCenter, NSNotificationCenter, NSString};
    let workspace = NSWorkspace::sharedWorkspace().notificationCenter();
    let distributed = NSDistributedNotificationCenter::defaultCenter();
    for (center, names, is_locked) in [
        (
            &*workspace as &NSNotificationCenter,
            &[
                "NSWorkspaceWillSleepNotification",
                "NSWorkspaceSessionDidResignActiveNotification",
                "NSWorkspaceScreensDidSleepNotification",
            ][..],
            true,
        ),
        (
            &*workspace,
            &[
                "NSWorkspaceDidWakeNotification",
                "NSWorkspaceSessionDidBecomeActiveNotification",
                "NSWorkspaceScreensDidWakeNotification",
            ][..],
            false,
        ),
        (&*distributed, &["com.apple.screenIsLocked"][..], true),
        (&*distributed, &["com.apple.screenIsUnlocked"][..], false),
    ] {
        for name in names {
            let block = RcBlock::new(
                move |_: std::ptr::NonNull<objc2_foundation::NSNotification>| {
                    system_event(is_locked);
                },
            );
            let token: Retained<ProtocolObject<dyn NSObjectProtocol>> = unsafe {
                center.addObserverForName_object_queue_usingBlock(
                    Some(&NSString::from_str(name)),
                    None,
                    None,
                    &block,
                )
            };
            // NSNotificationCenter owns the block; keep the observer alive.
            std::mem::forget(token);
        }
    }
    OBSERVED.store(true, Ordering::SeqCst);
}

/// Authorization metadata only; never retains the copied password.
#[derive(Clone)]
pub struct SecretValidity {
    epoch: u64,
    deadline: Instant,
    lease: Option<(Weak<Session>, u64)>,
}
impl SecretValidity {
    pub fn valid(&self) -> bool {
        self.valid_at(Instant::now(), epoch(), locked())
    }
    fn valid_at(&self, now: Instant, epoch: u64, locked: bool) -> bool {
        self.epoch == epoch
            && !locked
            && now < self.deadline
            && self.lease.as_ref().is_none_or(|(s, generation)| {
                s.upgrade().is_some_and(|s| s.generation() == *generation)
            })
    }
}

#[derive(Clone)]
pub struct GrantedSecret {
    pub text: Secret,
    epoch: u64,
    deadline: Instant,
    lease: Option<(Weak<Session>, u64)>,
}
impl GrantedSecret {
    pub fn transient(text: String, epoch: u64) -> Self {
        Self {
            text: Secret(text),
            epoch,
            deadline: Instant::now() + Duration::from_secs(30),
            lease: None,
        }
    }
    pub fn valid(&self) -> bool {
        self.valid_at(Instant::now(), epoch(), locked())
    }
    pub fn validity(&self) -> SecretValidity {
        SecretValidity {
            epoch: self.epoch,
            deadline: self.deadline,
            lease: self.lease.clone(),
        }
    }
    fn valid_at(&self, now: Instant, epoch: u64, locked: bool) -> bool {
        self.validity().valid_at(now, epoch, locked)
    }
    pub fn remaining(&self, max: Duration) -> Duration {
        self.deadline
            .saturating_duration_since(Instant::now())
            .min(max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn verification_replies_are_single_use_and_bound_to_the_live_request() {
        let session = Session::default();
        let reply = session
            .begin_auth_at(AuthKind::TwoFactor, 0, 19, 19, false)
            .unwrap();
        let id = session.auth.lock().unwrap().as_ref().unwrap().info.id;
        assert!(
            session
                .answer_auth_at(id + 1, "123456".into(), 19, false)
                .is_err()
        );
        assert!(
            session
                .answer_auth_at(id, "123\n456".into(), 19, false)
                .is_err()
        );
        session
            .answer_auth_at(id, "123456".into(), 19, false)
            .unwrap();
        assert_eq!(reply.recv().unwrap().0, "123456");
        assert!(
            session
                .answer_auth_at(id, "123456".into(), 19, false)
                .is_err()
        );
    }
    #[test]
    fn lock_and_epoch_changes_refuse_verification_and_drop_the_reply_channel() {
        let session = Session::default();
        let reply = session
            .begin_auth_at(AuthKind::DeviceVerification, 0, 19, 19, false)
            .unwrap();
        let id = session.auth.lock().unwrap().as_ref().unwrap().info.id;
        assert!(
            session
                .answer_auth_at(id, "123456".into(), 19, true)
                .is_err()
        );
        assert!(
            session
                .answer_auth_at(id, "123456".into(), 20, false)
                .is_err()
        );
        session.invalidate();
        assert!(matches!(
            reply.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Disconnected)
        ));
        assert!(
            session
                .answer_auth_at(id, "123456".into(), 19, false)
                .is_err()
        );
    }
    fn update(ttl: u64) -> Update {
        Update {
            data: Secret("synthetic-session".into()),
            ttl_seconds: ttl,
            expires_at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs()
                + MAX_SESSION_SECONDS,
        }
    }
    fn stored(deadline: Instant) -> Stored {
        Stored {
            data: Secret("synthetic-session".into()),
            deadline,
            generation: 0,
            epoch: 19,
        }
    }
    #[test]
    fn monotonic_expiry_and_system_lock_drop_the_snapshot() {
        let session = Session::default();
        let now = Instant::now();
        for (at, epoch, locked) in [
            (now + Duration::from_secs(1), 19, false),
            (now, 20, false),
            (now, 19, true),
        ] {
            let mut state = Some(stored(now + Duration::from_secs(1)));
            assert!(session.read_at(&mut state, at, epoch, locked).is_none());
            assert!(state.is_none());
        }
    }
    #[test]
    fn one_month_session_is_accepted_without_a_one_hour_clamp() {
        let session = Session::default();
        let start = Instant::now();
        let mut state = None;
        session
            .commit(
                &mut state,
                Some(update(MAX_SESSION_SECONDS)),
                None,
                true,
                start,
                0,
                19,
            )
            .unwrap();
        let deadline = state.as_ref().unwrap().deadline;
        assert!(deadline > start + Duration::from_secs(MAX_SESSION_SECONDS - 2));
        assert!(deadline <= start + Duration::from_secs(MAX_SESSION_SECONDS));
        assert!(session.read_at(&mut state, deadline, 19, false).is_none());
    }
    #[test]
    fn refresh_never_extends_the_original_deadline() {
        let session = Session::default();
        let start = Instant::now();
        let original = start + Duration::from_secs(5);
        let mut state = None;
        session
            .commit(
                &mut state,
                Some(update(3600)),
                Some(original),
                false,
                start,
                0,
                19,
            )
            .unwrap();
        assert_eq!(state.unwrap().deadline, original);
    }
    #[test]
    fn only_unlock_can_create_a_new_session_and_bad_ttl_fails_closed() {
        let session = Session::default();
        for (ttl, unlock) in [(300, false), (0, true), (MAX_SESSION_SECONDS + 1, true)] {
            let mut state = Some(stored(Instant::now() + Duration::from_secs(60)));
            assert!(
                session
                    .commit(
                        &mut state,
                        Some(update(ttl)),
                        None,
                        unlock,
                        Instant::now(),
                        0,
                        19
                    )
                    .is_err()
            );
            assert!(state.is_none());
        }
    }
    #[test]
    fn invalidation_during_a_busy_request_cannot_resurrect_its_session() {
        let session = Session::default();
        let mut state = session.state.lock().unwrap();
        session.invalidate(); // Must not block on the in-flight request's mutex.
        session
            .commit(
                &mut state,
                Some(update(300)),
                None,
                true,
                Instant::now(),
                0,
                19,
            )
            .unwrap();
        assert!(
            session
                .read_at(&mut state, Instant::now(), 19, false)
                .is_none()
        );
        assert!(state.is_none());
    }
    #[test]
    fn delayed_copy_or_reveal_is_rejected_after_lock_expiry_or_epoch_change() {
        let session = Arc::new(Session::default());
        let now = Instant::now();
        let grant = GrantedSecret {
            text: Secret("synthetic-password".into()),
            epoch: 19,
            deadline: now + Duration::from_secs(5),
            lease: Some((Arc::downgrade(&session), 0)),
        };
        assert!(grant.valid_at(now, 19, false));
        assert!(!grant.valid_at(now, 19, true));
        assert!(!grant.valid_at(now, 20, false));
        assert!(!grant.valid_at(now + Duration::from_secs(5), 19, false));
        session.invalidate();
        assert!(!grant.valid_at(now, 19, false));
    }
    #[test]
    fn clipboard_authorization_outlives_the_view_grant_but_not_revocation_or_expiry() {
        let session = Arc::new(Session::default());
        let now = Instant::now();
        let grant = GrantedSecret {
            text: Secret("synthetic-password".into()),
            epoch: 19,
            deadline: now + Duration::from_secs(30),
            lease: Some((Arc::downgrade(&session), 0)),
        };
        let authorization = grant.validity();
        drop(grant);
        assert!(authorization.valid_at(now + Duration::from_secs(1), 19, false));
        assert!(!authorization.valid_at(now, 19, true));
        assert!(!authorization.valid_at(now, 20, false));
        assert!(!authorization.valid_at(now + Duration::from_secs(30), 19, false));
        session.invalidate();
        assert!(!authorization.valid_at(now, 19, false));
    }
    #[test]
    fn empty_response_erases_the_session() {
        let session = Session::default();
        let mut state = Some(stored(Instant::now() + Duration::from_secs(60)));
        session
            .commit(&mut state, None, None, false, Instant::now(), 0, 19)
            .unwrap();
        assert!(state.is_none());
    }
}

#[cfg(test)]
mod native_tests {
    use super::*;
    #[test]
    #[ignore = "Verifies local NSWorkspace observer delivery without actually locking or sleeping the Mac"]
    fn workspace_notification_invalidates_the_session() {
        use objc2_foundation::NSString;
        install();
        let session = Session::new();
        let generation = session.generation();
        let center = objc2_app_kit::NSWorkspace::sharedWorkspace().notificationCenter();
        let previous = epoch();
        // NSWorkspace's center is local to this process. This does not send an
        // OS power command or a distributed screen-lock notification.
        unsafe {
            center.postNotificationName_object(
                &NSString::from_str("NSWorkspaceWillSleepNotification"),
                None,
            );
        }
        assert!(locked());
        assert!(epoch() > previous);
        assert!(session.generation() > generation);
        unsafe {
            center.postNotificationName_object(
                &NSString::from_str("NSWorkspaceDidWakeNotification"),
                None,
            );
        }
        assert!(!locked());
    }
}
