use super::binding::Binding;
use base64::Engine;
use serde_json::{Value, json};
use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(crate) struct TestHome {
    root: tempfile::TempDir,
    pub(crate) path: PathBuf,
}

impl TestHome {
    pub(crate) fn new(login: &Value) -> Self {
        let root = tempfile::tempdir().unwrap();
        let store = root.path().join("codex-accounts");
        let path = store.join("work");
        std::fs::create_dir_all(&path).unwrap();
        for dir in [root.path(), &store, &path] {
            chmod(dir, 0o700);
        }
        private_file(&store.join(".selected"), b"work\n");
        private_file(&path.join(".duolane-ready"), b"ready\n");
        private_file(&path.join("auth.json.duolane.lock"), b"");
        let home = Self { root, path };
        home.save(login);
        home
    }

    pub(crate) fn save(&self, login: &Value) {
        private_file(&self.path.join("auth.json"), login.to_string().as_bytes());
    }

    pub(crate) fn saved(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.path.join("auth.json")).unwrap()).unwrap()
    }

    pub(crate) fn bind(&self) -> Arc<Binding> {
        Arc::new(
            Binding::named(self.root.path(), || {})
                .unwrap()
                .expect("a named home is selected"),
        )
    }

    pub(crate) fn lock(&self) -> std::fs::File {
        std::fs::File::open(self.path.join("auth.json.duolane.lock")).unwrap()
    }
}

pub(crate) fn chmod(path: &Path, mode: u32) {
    std::fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
}

pub(crate) fn private_file(path: &Path, bytes: &[u8]) {
    std::fs::write(path, bytes).unwrap();
    chmod(path, 0o600);
}

pub(crate) fn jwt(claims: &Value) -> String {
    let body = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims.to_string());
    format!("e30.{body}.toy")
}

pub(crate) fn login(label: &str, account: Option<&str>, email: Option<&str>) -> Value {
    json!({"tokens": {
        "access_token": format!("toy-{label}"),
        "refresh_token": format!("toy-refresh-{label}"),
        "account_id": account,
        "id_token": email.map(|email| jwt(&json!({"email": email}))),
    }})
}
