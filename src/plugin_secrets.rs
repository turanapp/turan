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
