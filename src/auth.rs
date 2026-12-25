use anyhow::Result;
use serde::{Serialize, de::DeserializeOwned};

pub trait AuthStorage<T>: Send + Sync
where
    T: Serialize + DeserializeOwned + Send + Sync + Clone,
{
    fn load(&self) -> Result<Option<T>>;
    fn save(&self, value: T) -> Result<()>;
    fn clear(&self) -> Result<()>;
    fn path(&self) -> String;

    fn load_with_id_token(&self) -> Result<Option<(T, Option<String>)>> {
        Ok(self.load()?.map(|value| (value, None)))
    }

    fn reload_with_id_token(&self) -> Result<Option<(T, Option<String>)>> {
        self.load_with_id_token()
    }

    fn save_with_id_token(&self, value: T, _id_token: Option<String>) -> Result<()> {
        self.save(value)
    }

    fn missing_login(&self) -> Option<String> {
        None
    }

    fn login_command(&self) -> String {
        "codex login".to_owned()
    }

    fn lock_for_refresh(&self) -> Result<Option<std::fs::File>> {
        Ok(None)
    }
}

pub fn constant_time_eq(candidate: &str, secret: &str) -> bool {
    let secret = secret.as_bytes();
    let modulus = secret.len().max(1);
    let diff = candidate.bytes().enumerate().fold(
        candidate.len() ^ secret.len(),
        |diff, (index, byte)| {
            let expected = secret.get(index % modulus).copied().unwrap_or_default();
            diff | usize::from(byte ^ expected)
        },
    );
    std::hint::black_box(diff) == 0
}

pub struct InMemoryAuthStore<T>
where
    T: Serialize + DeserializeOwned + Send + Sync + Clone,
{
    inner: std::sync::Arc<std::sync::Mutex<Option<T>>>,
}

impl<T> Default for InMemoryAuthStore<T>
where
    T: Serialize + DeserializeOwned + Send + Sync + Clone,
{
    fn default() -> Self {
        Self::new()
    }
}

impl<T> InMemoryAuthStore<T>
where
    T: Serialize + DeserializeOwned + Send + Sync + Clone,
{
    pub fn new() -> Self {
        Self {
            inner: std::sync::Arc::new(std::sync::Mutex::new(None)),
        }
    }
}

impl<T> Clone for InMemoryAuthStore<T>
where
    T: Serialize + DeserializeOwned + Send + Sync + Clone,
{
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }
}

impl<T> AuthStorage<T> for InMemoryAuthStore<T>
where
    T: Serialize + DeserializeOwned + Send + Sync + Clone,
{
    fn load(&self) -> Result<Option<T>> {
        let inner = self
            .inner
            .lock()
            .map_err(|err| anyhow::anyhow!(err.to_string()))?;
        Ok(inner.clone())
    }

    fn save(&self, value: T) -> Result<()> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|err| anyhow::anyhow!(err.to_string()))?;
        *inner = Some(value);
        Ok(())
    }

    fn clear(&self) -> Result<()> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|err| anyhow::anyhow!(err.to_string()))?;
        *inner = None;
        Ok(())
    }

    fn path(&self) -> String {
        "memory".to_string()
    }
}
