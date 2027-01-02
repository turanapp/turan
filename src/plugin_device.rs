//! Native, installation/server/account-scoped two-factor remember credentials.
use crate::{plugin_secrets::SecretStore, plugin_security::Secret};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
const TTL: u64 = 30 * 24 * 60 * 60;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    id: String,
    token: Option<Secret>,
    issued: u64,
    expires: u64,
}
pub struct Context {
    field: String,
    id: String,
    remember: bool,
    forget: bool,
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn token_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 16384 && !s.chars().any(|c| c.is_control() || c.is_whitespace())
}
fn scope(server: &str, email: &str) -> Result<String, String> {
    let mut u = url::Url::parse(server).map_err(|_| "Choose a valid HTTPS server.")?;
    if u.scheme() != "https"
        || u.host_str().is_none()
        || !u.username().is_empty()
        || u.password().is_some()
        || u.query().is_some()
        || u.fragment().is_some()
    {
        return Err("Choose a valid HTTPS server.".into());
    }
    let path = u.path().trim_end_matches('/').to_owned();
    u.set_path(&path);
    let email = email.trim().to_lowercase();
    if !email.contains('@')
        || email.len() > 254
        || email.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err("Enter a valid Bitwarden email address.".into());
    }
    Ok(format!(
        "remember-device:{:x}",
        Sha256::digest(serde_json::to_vec(&(u.as_str().trim_end_matches('/'), email)).unwrap())
    ))
}
impl Context {
    pub fn prepare(
        store: &impl SecretStore,
        plugin: &str,
        directory: &Path,
        values: &Map<String, Value>,
        preferences: &Map<String, Value>,
        forget: bool,
    ) -> Result<(Self, Secret), String> {
        let server = values
            .get("server")
            .or_else(|| preferences.get("server_url"))
            .and_then(Value::as_str)
            .unwrap_or("https://vault.bitwarden.com");
        let email = values
            .get("email")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let field = scope(server, email)?;
        let raw = store.read(plugin, directory, &field)?.map(Secret);
        if raw.as_ref().is_some_and(|r| r.0.len() > 32768) {
            store.write(plugin, directory, &field, None)?;
            return Err("Invalid device credential in Keychain.".into());
        }
        let at = now();
        let mut record = raw
            .as_ref()
            .and_then(|r| serde_json::from_str::<Record>(&r.0).ok())
            .filter(|r| {
                !r.id.is_empty()
                    && r.id.len() <= 64
                    && r.id.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-')
                    && r.issued <= at
                    && r.expires > at
                    && r.expires <= r.issued.saturating_add(TTL)
                    && r.token.as_ref().is_none_or(|s| token_ok(&s.0))
            });
        if raw.is_some() && record.is_none() {
            store.write(plugin, directory, &field, None)?;
        }
        if record.is_none() {
            let mut random = [0u8; 16];
            getrandom::getrandom(&mut random).map_err(|_| "Secure random source unavailable.")?;
            let id = format!(
                "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-4{:01x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
                random[0],
                random[1],
                random[2],
                random[3],
                random[4],
                random[5],
                random[6] & 15,
                random[7],
                (random[8] & 63) | 128,
                random[9],
                random[10],
                random[11],
                random[12],
                random[13],
                random[14],
                random[15]
            );
            record = Some(Record {
                id,
                token: None,
                issued: at,
                expires: at + TTL,
            });
        }
        let mut record = record.unwrap();
        let remember = (values.get("remember_device") == Some(&Value::Bool(true))
            || record.token.is_some())
            && !forget;
        // Existing saved trust is reused; Forget Device removes it explicitly.
        if forget {
            record.token = None;
        }
        let payload =
            Secret(serde_json::to_string(&record).map_err(|_| "Invalid device credential.")?);
        Ok((
            Self {
                field,
                id: record.id.clone(),
                remember,
                forget,
            },
            payload,
        ))
    }
    pub fn finish(
        &self,
        store: &impl SecretStore,
        plugin: &str,
        directory: &Path,
        token: Option<Secret>,
        rejected: bool,
        unlocked: bool,
    ) -> Result<(), String> {
        if rejected || self.forget {
            store.write(plugin, directory, &self.field, None)?;
        }
        if self.forget {
            if token.is_some() {
                return Err("Forget-device response cannot issue credentials.".into());
            }
            return Ok(());
        }
        if token.is_some() && (!self.remember || !unlocked) {
            return Err("Unrequested device credential.".into());
        }
        if unlocked {
            if token.as_ref().is_some_and(|s| !token_ok(&s.0)) {
                return Err("Invalid device credential.".into());
            }
            // Keep an existing remember token when a refresh is not returned.
            if self.remember
                && token.is_none()
                && !rejected
                && store.read(plugin, directory, &self.field)?.is_some()
            {
                return Ok(());
            }
            let at = now();
            let record = Record {
                id: self.id.clone(),
                token,
                issued: at,
                expires: at + TTL,
            };
            let raw =
                Secret(serde_json::to_string(&record).map_err(|_| "Invalid device credential.")?);
            store.write(plugin, directory, &self.field, Some(&raw.0))?;
        }
        Ok(())
    }
    pub fn clear_for_request(
        store: &impl SecretStore,
        plugin: &str,
        directory: &Path,
        values: &Map<String, Value>,
        preferences: &Map<String, Value>,
    ) -> Result<(), String> {
        let server = values
            .get("server")
            .or_else(|| preferences.get("server_url"))
            .and_then(Value::as_str)
            .unwrap_or("https://vault.bitwarden.com");
        let email = values
            .get("email")
            .and_then(Value::as_str)
            .unwrap_or_default();
        store.write(plugin, directory, &scope(server, email)?, None)
    }
    pub fn revoke(
        &self,
        store: &impl SecretStore,
        plugin: &str,
        directory: &Path,
    ) -> Result<(), String> {
        store.write(plugin, directory, &self.field, None)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugin_secrets::MemoryStore;
    use serde_json::json;
    #[test]
    fn scopes_include_server_and_normalized_account() {
        assert_eq!(
            scope("https://example.com/", " A@B.com ").unwrap(),
            scope("https://example.com", "a@b.com").unwrap()
        );
        assert_ne!(
            scope("https://a.com", "a@b.com").unwrap(),
            scope("https://b.com", "a@b.com").unwrap()
        );
        assert!(scope("http://a.com", "a@b.com").is_err());
    }
    #[test]
    fn trust_requires_opt_in_success_and_is_forgettable() {
        let store = MemoryStore(std::cell::RefCell::new(std::collections::HashMap::new()));
        let dir = Path::new("/test-install");
        let values = json!({"email":"test@example.test","server":"https://vault.bitwarden.com","remember_device":true});
        let (c, _) = Context::prepare(
            &store,
            "bw",
            dir,
            values.as_object().unwrap(),
            &Map::new(),
            false,
        )
        .unwrap();
        assert!(
            c.finish(
                &store,
                "bw",
                dir,
                Some(Secret("token".into())),
                false,
                false
            )
            .is_err()
        );
        c.finish(&store, "bw", dir, Some(Secret("token".into())), false, true)
            .unwrap();
        let (_, payload) = Context::prepare(
            &store,
            "bw",
            dir,
            values.as_object().unwrap(),
            &Map::new(),
            false,
        )
        .unwrap();
        assert!(payload.0.contains("token"));
        let (_, other) = Context::prepare(
            &store,
            "bw",
            Path::new("/other-install"),
            values.as_object().unwrap(),
            &Map::new(),
            false,
        )
        .unwrap();
        assert!(!other.0.contains("\"token\":\"token\""));
        c.finish(&store, "bw", dir, None, true, false).unwrap();
        assert!(store.read("bw", dir, &c.field).unwrap().is_none());
    }
    #[test]
    fn expired_future_corrupt_and_overlong_records_are_never_sent_to_plugins() {
        let store = MemoryStore(Default::default());
        let dir = Path::new("/isolated-install");
        let values = json!({"email":"test@example.test","server":"https://vault.bitwarden.com","remember_device":true});
        let field = scope("https://vault.bitwarden.com", "test@example.test").unwrap();
        for raw in [json!({"id":"12345678-1234-4234-8234-123456789012","token":"EXPIRED_SECRET","issued":1,"expires":2}).to_string(),json!({"id":"12345678-1234-4234-8234-123456789012","token":"EXPIRED_SECRET","issued":now()+100,"expires":now()+TTL+100}).to_string(),"invalid".into()] {
            store.write("bw",dir,&field,Some(&raw)).unwrap();
            let(_,payload)=Context::prepare(&store,"bw",dir,values.as_object().unwrap(),&Map::new(),false).unwrap();
            assert!(!payload.0.contains("EXPIRED_SECRET"));assert!(store.read("bw",dir,&field).unwrap().is_none());
        }
        store
            .write("bw", dir, &field, Some(&"x".repeat(32769)))
            .unwrap();
        assert!(
            Context::prepare(
                &store,
                "bw",
                dir,
                values.as_object().unwrap(),
                &Map::new(),
                false
            )
            .is_err()
        );
        assert!(store.read("bw", dir, &field).unwrap().is_none());
    }
    #[test]
    fn saved_trust_is_automatic_does_not_extend_its_deadline_and_forget_is_explicit() {
        let store = MemoryStore(Default::default());
        let dir = Path::new("/isolated-install");
        let mut values = json!({"email":"test@example.test","server":"https://vault.bitwarden.com","remember_device":true});
        let (c, _) = Context::prepare(
            &store,
            "bw",
            dir,
            values.as_object().unwrap(),
            &Map::new(),
            false,
        )
        .unwrap();
        c.finish(
            &store,
            "bw",
            dir,
            Some(Secret("remember-token".into())),
            false,
            true,
        )
        .unwrap();
        let before = store.read("bw", dir, &c.field).unwrap().unwrap();
        values["remember_device"] = json!(false);
        let (c, payload) = Context::prepare(
            &store,
            "bw",
            dir,
            values.as_object().unwrap(),
            &Map::new(),
            false,
        )
        .unwrap();
        assert!(payload.0.contains("remember-token"));
        c.finish(&store, "bw", dir, None, false, true).unwrap();
        assert_eq!(store.read("bw", dir, &c.field).unwrap().unwrap(), before);
        let (c, _) = Context::prepare(
            &store,
            "bw",
            dir,
            values.as_object().unwrap(),
            &Map::new(),
            true,
        )
        .unwrap();
        c.finish(&store, "bw", dir, None, true, false).unwrap();
        assert!(store.read("bw", dir, &c.field).unwrap().is_none());
    }
    #[test]
    fn keychain_failures_have_no_file_fallback_and_unrequested_tokens_are_rejected() {
        struct Failing;
        impl SecretStore for Failing {
            fn read(&self, _: &str, _: &Path, _: &str) -> Result<Option<String>, String> {
                Err("Keychain unavailable".into())
            }
            fn write(&self, _: &str, _: &Path, _: &str, _: Option<&str>) -> Result<(), String> {
                Err("Keychain unavailable".into())
            }
        }
        let values = json!({"email":"test@example.test","server":"https://vault.bitwarden.com"});
        assert!(
            Context::prepare(
                &Failing,
                "bw",
                Path::new("/no-files"),
                values.as_object().unwrap(),
                &Map::new(),
                false
            )
            .is_err()
        );
        let store = MemoryStore(Default::default());
        let (c, _) = Context::prepare(
            &store,
            "bw",
            Path::new("/no-files"),
            values.as_object().unwrap(),
            &Map::new(),
            false,
        )
        .unwrap();
        assert!(
            c.finish(
                &store,
                "bw",
                Path::new("/no-files"),
                Some(Secret("unrequested".into())),
                false,
                true
            )
            .is_err()
        );
        assert!(store.0.borrow().is_empty());
    }
}
