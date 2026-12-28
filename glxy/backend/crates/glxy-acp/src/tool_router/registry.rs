use std::collections::HashMap;
use std::sync::Arc;

use galaxy_code_executor_client::ExecServerClient;

use super::fs_router::FsRouter;

/// A connected executor together with its routing configuration.
pub struct ExecutorHandle {
    pub(crate) permission: glxy_sdk::custom_requests::ExecutorPermission,
    /// Unique name used as identifier and display label.
    pub name: String,
    /// URI this executor was connected to (e.g. `unixstream:///path`).
    pub uri: String,
    /// JSON-RPC client connected to this executor.
    pub client: ExecServerClient,
    /// Filesystem routing rules for this executor (built from mounts config).
    pub(crate) fs_router: FsRouter,
}

/// Thread-safe registry of named executors supporting runtime add/remove.
///
/// Each session receives a separate registry with its own filesystem routing.
/// The first registered executor is the default when a tool omits `executor`.
pub struct ExecutorRegistry {
    /// Insertion-ordered list of names (first = default).
    order: Vec<String>,
    executors: HashMap<String, Arc<ExecutorHandle>>,
}

impl Default for ExecutorRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ExecutorRegistry {
    pub fn new() -> Self {
        Self {
            order: Vec::new(),
            executors: HashMap::new(),
        }
    }

    /// First registered executor, used when agent omits `executor=` param.
    pub fn default_executor(&self) -> Option<Arc<ExecutorHandle>> {
        self.order
            .first()
            .and_then(|n| self.executors.get(n))
            .cloned()
    }

    pub fn get(&self, name: &str) -> Option<Arc<ExecutorHandle>> {
        self.executors.get(name).cloned()
    }

    pub fn all(&self) -> Vec<Arc<ExecutorHandle>> {
        self.order
            .iter()
            .filter_map(|n| self.executors.get(n))
            .cloned()
            .collect()
    }

    pub fn names(&self) -> Vec<String> {
        self.order.clone()
    }

    /// Hot-plug: add a new executor. If the name already exists, replaces it.
    /// The first-added executor remains the default.
    pub fn add(&mut self, handle: ExecutorHandle) {
        let name = handle.name.clone();
        if !self.executors.contains_key(&name) {
            self.order.push(name.clone());
        }
        self.executors.insert(name, Arc::new(handle));
    }

    /// Hot-plug: remove an executor by name. Returns the handle if it existed.
    pub fn remove(&mut self, name: &str) -> Option<Arc<ExecutorHandle>> {
        let handle = self.executors.remove(name)?;
        self.order.retain(|n| n != name);
        Some(handle)
    }

    pub fn is_empty(&self) -> bool {
        self.executors.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    struct NamedRegistry {
        order: Vec<String>,
    }

    impl NamedRegistry {
        fn new() -> Self {
            Self { order: Vec::new() }
        }

        fn add(&mut self, name: &str) {
            if !self.order.contains(&name.to_string()) {
                self.order.push(name.to_string());
            }
        }

        fn remove(&mut self, name: &str) -> bool {
            let existed = self.order.contains(&name.to_string());
            self.order.retain(|n| n != name);
            existed
        }

        fn default_name(&self) -> Option<&str> {
            self.order.first().map(|s| s.as_str())
        }
    }

    #[test]
    fn empty_registry_has_no_default() {
        let reg = NamedRegistry::new();
        assert_eq!(reg.default_name(), None);
    }

    #[test]
    fn first_added_is_default() {
        let mut reg = NamedRegistry::new();
        reg.add("alpha");
        reg.add("beta");
        assert_eq!(reg.default_name(), Some("alpha"));
    }

    #[test]
    fn remove_default_promotes_next() {
        let mut reg = NamedRegistry::new();
        reg.add("alpha");
        reg.add("beta");
        reg.add("gamma");
        reg.remove("alpha");
        assert_eq!(reg.default_name(), Some("beta"));
    }

    #[test]
    fn remove_nonexistent_returns_false() {
        let mut reg = NamedRegistry::new();
        reg.add("alpha");
        assert!(!reg.remove("missing"));
        assert_eq!(reg.default_name(), Some("alpha"));
    }

    #[test]
    fn add_duplicate_preserves_order() {
        let mut reg = NamedRegistry::new();
        reg.add("alpha");
        reg.add("beta");
        // Re-adding alpha should not change order
        reg.add("alpha");
        assert_eq!(reg.order, vec!["alpha", "beta"]);
    }
}
