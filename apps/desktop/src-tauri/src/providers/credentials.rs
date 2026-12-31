use super::ProviderError;

const SERVICE: &str = "wow-addon-manager";
const ACCOUNT: &str = "curseforge-api-key";

pub trait CredentialStore: Send + Sync {
    fn get(&self) -> Result<Option<String>, ProviderError>;
    fn set(&self, key: &str) -> Result<(), ProviderError>;
}

pub struct OsCredentialStore;

impl CredentialStore for OsCredentialStore {
    fn get(&self) -> Result<Option<String>, ProviderError> {
        let entry =
            keyring::Entry::new(SERVICE, ACCOUNT).map_err(|_| ProviderError::CredentialStore)?;
        match entry.get_password() {
            Ok(key) => Ok(Some(key)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(ProviderError::CredentialStore),
        }
    }

    fn set(&self, key: &str) -> Result<(), ProviderError> {
        let entry =
            keyring::Entry::new(SERVICE, ACCOUNT).map_err(|_| ProviderError::CredentialStore)?;
        entry
            .set_password(key)
            .map_err(|_| ProviderError::CredentialStore)
    }
}

pub fn has_key(store: &dyn CredentialStore) -> Result<bool, ProviderError> {
    match store.get()? {
        None => Ok(false),
        Some(key) => {
            validate_key(&key)?;
            Ok(true)
        }
    }
}

pub fn set_key(store: &dyn CredentialStore, key: &str) -> Result<(), ProviderError> {
    let key = key.trim();
    validate_key(key)?;
    store.set(key)
}

pub fn required_key(store: &dyn CredentialStore) -> Result<String, ProviderError> {
    let key = store.get()?.ok_or(ProviderError::MissingKey)?;
    validate_key(&key)?;
    Ok(key)
}

fn validate_key(key: &str) -> Result<(), ProviderError> {
    if key.is_empty() || key.len() > 4096 || !key.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(ProviderError::InvalidKey);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct FakeStore {
        key: Mutex<Option<String>>,
        fail: bool,
    }

    impl CredentialStore for FakeStore {
        fn get(&self) -> Result<Option<String>, ProviderError> {
            if self.fail {
                return Err(ProviderError::CredentialStore);
            }
            Ok(self.key.lock().unwrap().clone())
        }
        fn set(&self, key: &str) -> Result<(), ProviderError> {
            if self.fail {
                return Err(ProviderError::CredentialStore);
            }
            *self.key.lock().unwrap() = Some(key.into());
            Ok(())
        }
    }

    #[test]
    fn validates_and_stores_key_without_fallback() {
        let store = FakeStore::default();
        assert!(!has_key(&store).unwrap());
        assert!(set_key(&store, " \t ").is_err());
        assert!(set_key(&store, "key\ninjection").is_err());
        assert!(!has_key(&store).unwrap());
        set_key(&store, "  secret  ").unwrap();
        assert!(has_key(&store).unwrap());
        assert_eq!(required_key(&store).unwrap(), "secret");
    }

    #[test]
    fn inaccessible_store_is_not_missing() {
        let store = FakeStore {
            fail: true,
            ..Default::default()
        };
        assert!(matches!(
            has_key(&store),
            Err(ProviderError::CredentialStore)
        ));
        assert!(matches!(
            set_key(&store, "secret"),
            Err(ProviderError::CredentialStore)
        ));
        assert!(matches!(
            required_key(&store),
            Err(ProviderError::CredentialStore)
        ));
    }
}
