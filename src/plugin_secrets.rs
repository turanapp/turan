//! Plugin credentials live in macOS Keychain, never in preferences JSON.
use security_framework::passwords::{
    PasswordOptions, delete_generic_password, generic_password, set_generic_password,
};
use std::path::Path;

pub trait SecretStore {
    fn read(&self, plugin: &str, directory: &Path, field: &str) -> Result<Option<String>, String>;
    fn write(
        &self,
        plugin: &str,
        directory: &Path,
        field: &str,
        value: Option<&str>,
    ) -> Result<(), String>;
}
pub struct Keychain;
fn identity(plugin: &str, directory: &Path, field: &str) -> (String, String) {
    (
        format!("app.turan.plugin.{plugin}"),
        serde_json::json!([directory.to_string_lossy(), field]).to_string(),
    )
}
impl SecretStore for Keychain {
    fn read(&self, plugin: &str, directory: &Path, field: &str) -> Result<Option<String>, String> {
        let (service, account) = identity(plugin, directory, field);
        match generic_password(PasswordOptions::new_generic_password(&service, &account)) {
            Ok(bytes) => String::from_utf8(bytes)
                .map(Some)
                .map_err(|_| "Invalid credential data in Keychain.".into()),
            Err(error) if error.code() == -25300 => Ok(None),
            Err(error) => Err(format!(
                "Couldn't read plugin credential from Keychain ({}).",
                error.code()
            )),
        }
    }
    fn write(
        &self,
        plugin: &str,
        directory: &Path,
        field: &str,
        value: Option<&str>,
    ) -> Result<(), String> {
        let (service, account) = identity(plugin, directory, field);
        let outcome = match value {
            Some(value) => set_generic_password(&service, &account, value.as_bytes()),
            None => delete_generic_password(&service, &account),
        };
        match outcome {
            Ok(()) => Ok(()),
            Err(error) if value.is_none() && error.code() == -25300 => Ok(()),
            Err(error) => Err(format!(
                "Couldn't update plugin credential in Keychain ({}).",
                error.code()
            )),
        }
    }
}

#[cfg(test)]
pub struct MemoryStore(pub std::cell::RefCell<std::collections::HashMap<String, String>>);
#[cfg(test)]
impl SecretStore for MemoryStore {
    fn read(&self, plugin: &str, directory: &Path, field: &str) -> Result<Option<String>, String> {
        let (service, account) = identity(plugin, directory, field);
        Ok(self
            .0
            .borrow()
            .get(&format!("{service}/{account}"))
            .cloned())
    }
    fn write(
        &self,
        plugin: &str,
        directory: &Path,
        field: &str,
        value: Option<&str>,
    ) -> Result<(), String> {
        let (service, account) = identity(plugin, directory, field);
        let id = format!("{service}/{account}");
        if let Some(value) = value {
            self.0.borrow_mut().insert(id, value.into());
        } else {
            self.0.borrow_mut().remove(&id);
        }
        Ok(())
    }
}

/// Bind credentials to their explicit server/account preferences. Legacy
/// unscoped credentials are deliberately never reused for a scoped field.
pub fn storage_key(
    field: &crate::plugin_form::Field,
    values: &serde_json::Map<String, serde_json::Value>,
) -> String {
    if field.secret_scope.is_empty() {
        return field.id.clone();
    }
    use sha2::{Digest, Sha256};
    let scope: Vec<_> = field
        .secret_scope
        .iter()
        .map(|id| (id, values.get(id)))
        .collect();
    format!(
        "{}:scope:{:x}",
        field.id,
        Sha256::digest(serde_json::to_vec(&scope).expect("scope serializes"))
    )
}

/// Remove all session snapshots created by the initial Python prototype. API
/// credentials use a different service and are never included in this query.
fn legacy_unscoped_account(account: &str) -> bool {
    serde_json::from_str::<Vec<String>>(account)
        .ok()
        .is_some_and(|parts| parts.len() == 2 && parts[1] == "client_secret")
}
pub fn delete_legacy_bitwarden_sessions() -> Result<(), String> {
    use security_framework::item::{ItemClass, ItemSearchOptions};
    match ItemSearchOptions::new().class(ItemClass::generic_password()).service("app.turan.bitwarden.state.v1").delete() {
        Ok(()) => {},
        Err(error) if error.code() == -25300 => {},
        Err(_) => return Err("Legacy Bitwarden sessions could not be removed from Keychain. Secure vault access remains disabled.".into()),
    }
    let service = "app.turan.plugin.turan.bitwarden";
    let entries = match ItemSearchOptions::new()
        .class(ItemClass::generic_password())
        .service(service)
        .limit(security_framework::item::Limit::All)
        .load_attributes(true)
        .search()
    {
        Ok(entries) => entries,
        Err(error) if error.code() == -25300 => return Ok(()),
        Err(_) => return Err(
            "Legacy credential scope could not be verified. Secure vault access remains disabled."
                .into(),
        ),
    };
    for entry in entries {
        if let Some(account) = entry
            .simplify_dict()
            .and_then(|attributes| attributes.get("acct").cloned())
            .filter(|account| legacy_unscoped_account(account))
        {
            match delete_generic_password(service, &account) {
                Ok(()) => {},
                Err(error) if error.code() == -25300 => {},
                Err(_) => return Err("Unscoped legacy API credential could not be removed. Reconfigure Bitwarden after unlocking Keychain.".into()),
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod native_tests {
    use super::*;
    #[test]
    fn legacy_migration_only_removes_the_old_unscoped_field() {
        assert!(legacy_unscoped_account(
            r#"["/private/plugin","client_secret"]"#
        ));
        assert!(!legacy_unscoped_account(
            r#"["/private/plugin","client_secret:scope:123"]"#
        ));
        assert!(!legacy_unscoped_account(
            r#"["/private/plugin","different_key"]"#
        ));
        assert!(!legacy_unscoped_account("malformed"));
    }
    #[test]
    #[ignore = "Uses the real macOS Keychain with an isolated synthetic item"]
    fn native_keychain_round_trip_is_scoped_and_removable() {
        let directory = tempfile::tempdir().unwrap();
        let field: crate::plugin_form::Field = serde_json::from_value(
            serde_json::json!({"id":"key","label":"Key","type":"secret","secret_scope":["server"]}),
        )
        .unwrap();
        let a = serde_json::from_value(serde_json::json!({"server":"https://a.example"})).unwrap();
        let b = serde_json::from_value(serde_json::json!({"server":"https://b.example"})).unwrap();
        let ka = storage_key(&field, &a);
        let kb = storage_key(&field, &b);
        struct Remove<'a>(&'a Path, &'a str);
        impl Drop for Remove<'_> {
            fn drop(&mut self) {
                let _ = Keychain.write("security-integration-test", self.0, self.1, None);
            }
        }
        let _remove = Remove(directory.path(), &ka);
        Keychain
            .write(
                "security-integration-test",
                directory.path(),
                &ka,
                Some("SYNTHETIC_KEYCHAIN_SECURITY_TEST_VALUE"),
            )
            .unwrap();
        assert_eq!(
            Keychain
                .read("security-integration-test", directory.path(), &ka)
                .unwrap()
                .as_deref(),
            Some("SYNTHETIC_KEYCHAIN_SECURITY_TEST_VALUE")
        );
        assert!(
            Keychain
                .read("security-integration-test", directory.path(), &kb)
                .unwrap()
                .is_none()
        );
        Keychain
            .write("security-integration-test", directory.path(), &ka, None)
            .unwrap();
        assert!(
            Keychain
                .read("security-integration-test", directory.path(), &ka)
                .unwrap()
                .is_none()
        );
    }
}
