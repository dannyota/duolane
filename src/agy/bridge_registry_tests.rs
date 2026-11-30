use super::*;

#[test]
fn evicts_least_recently_used_closed_store() {
    let dir = tempfile::tempdir().unwrap();
    let bridge = Bridge::new("/unused".into(), false, false);
    let mut paths = Vec::new();
    for n in 0..256 {
        let path = dir.path().join(n.to_string());
        std::fs::create_dir(&path).unwrap();
        let workspace = Workspace::resolve(&path).unwrap();
        let (hub, operation) = bridge
            .project(&workspace.path, workspace.dev, workspace.ino)
            .unwrap();
        hub.remember("saved");
        drop(operation);
        drop(hub);
        bridge.inner.state.lock().unwrap().projects.clear();
        paths.push(workspace.path);
    }
    let store = bridge.inner.state.lock().unwrap().records[&paths[0]].clone();
    assert!(store.contains("saved"));
    let path = dir.path().join("new");
    std::fs::create_dir(&path).unwrap();
    let workspace = Workspace::resolve(&path).unwrap();
    drop(
        bridge
            .project(&workspace.path, workspace.dev, workspace.ino)
            .unwrap(),
    );
    let state = bridge.inner.state.lock().unwrap();
    assert!(!state.records.contains_key(&paths[1]));
    for (n, path) in paths.iter().enumerate() {
        if n != 1 {
            assert!(state.records[path].contains("saved"));
        }
    }
}

#[test]
fn retains_store_with_open_hub() {
    let dir = tempfile::tempdir().unwrap();
    let mut bridge = Bridge::new("/unused".into(), false, false);
    Arc::get_mut(&mut bridge.inner).unwrap().limit = 2;
    let mut paths = Vec::new();
    let mut held = None;
    for n in 0..=256 {
        let path = dir.path().join(n.to_string());
        std::fs::create_dir(&path).unwrap();
        let workspace = Workspace::resolve(&path).unwrap();
        let (hub, operation) = bridge
            .project(&workspace.path, workspace.dev, workspace.ino)
            .unwrap();
        hub.remember("saved");
        if n == 0 {
            held = Some((hub, operation));
        }
        paths.push(workspace.path);
    }
    let state = bridge.inner.state.lock().unwrap();
    assert!(state.records[&paths[0]].contains("saved"));
    assert!(!state.records.contains_key(&paths[1]));
    drop(state);
    drop(held);
}
