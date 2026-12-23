//! A module built while commits keep adopting other registries is built
//! again, a bounded number of times.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

use super::*;

/// A module type each of whose builds is overtaken by a commit adopting
/// another registry, as a reload changing a development's definition does.
#[derive(Clone, Default)]
struct OvertakenFactory {
    live: Arc<OnceLock<LiveGraph>>,
    builds: Arc<AtomicUsize>,
}

impl crate::ModuleFactory for OvertakenFactory {
    fn type_id(&self) -> &'static str {
        "overtaken"
    }

    fn build(
        &self,
        sample_rate: u32,
        _config: &serde_json::Value,
    ) -> Result<crate::ModuleBuildResult, Box<dyn std::error::Error>> {
        self.builds.fetch_add(1, Ordering::Relaxed);
        let live = self.live.get().expect("linked before it builds");
        let empty = live.begin().prepare()?;
        let registry = Arc::new((*live.registry.current()).clone());
        live.commit_adopting(empty, Some(registry), |_| {})?;
        ModuleRegistry::default().build("oscillator", sample_rate, &serde_json::json!({}))
    }
}

#[test]
fn an_edit_overtaken_at_every_build_fails_having_changed_nothing() {
    let overtaken = OvertakenFactory::default();
    let mut rig = Rig::new(BASE);
    rig.registry.register(overtaken.clone());
    rig.adopt_registry();
    assert!(overtaken.live.set(rig.live.clone()).is_ok());

    let added = (rig.live).add_module(SAMPLE_RATE, "late", "overtaken", &serde_json::json!({}));
    assert!(matches!(added, Err(GraphCommandError::TopologyMoved)));
    assert_eq!(
        overtaken.builds.load(Ordering::Relaxed),
        build::BUILD_ATTEMPTS
    );
    assert!(!rig.live.state.lock().unwrap().modules.contains_key("late"));
}
