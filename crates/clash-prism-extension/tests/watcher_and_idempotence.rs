//! Regression tests: repeated apply must not stack patches, and the watcher
//! must only recompile after a file change (not on every idle tick).

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use clash_prism_extension::{ApplyOptions, ApplyStatus, PrismEvent, PrismExtension, PrismHost};

struct CountingHost {
    running: Mutex<String>,
    workspace: PathBuf,
    applies: AtomicUsize,
}

#[derive(Clone)]
struct Handle(std::sync::Arc<CountingHost>);

impl PrismHost for Handle {
    fn read_running_config(&self) -> Result<String, String> {
        Ok(self.0.running.lock().unwrap().clone())
    }
    fn apply_config(&self, config: &str) -> Result<ApplyStatus, String> {
        *self.0.running.lock().unwrap() = config.to_string();
        self.0.applies.fetch_add(1, Ordering::SeqCst);
        Ok(ApplyStatus {
            files_saved: true,
            hot_reload_success: true,
            message: String::new(),
            restarted: false,
        })
    }
    fn get_prism_workspace(&self) -> Result<PathBuf, String> {
        Ok(self.0.workspace.clone())
    }
    fn notify(&self, _event: PrismEvent) {}
}

const BASE: &str = "proxies:\n  - {name: A, type: ss, server: a, port: 1, cipher: aes-128-gcm, password: x}\nrules:\n  - MATCH,DIRECT\n";

fn setup() -> (tempfile::TempDir, std::sync::Arc<CountingHost>) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("10-rules.prism.yaml"),
        "rules:\n  $prepend:\n    - DOMAIN-SUFFIX,example.com,DIRECT\n",
    )
    .unwrap();
    let host = std::sync::Arc::new(CountingHost {
        running: Mutex::new(BASE.to_string()),
        workspace: dir.path().to_path_buf(),
        applies: AtomicUsize::new(0),
    });
    (dir, host)
}

fn rule_count(cfg: &str) -> usize {
    cfg.matches("DOMAIN-SUFFIX,example.com,DIRECT").count()
}

#[test]
fn repeated_apply_does_not_stack_rules() {
    let (_dir, host) = setup();
    let ext = PrismExtension::new(Handle(host.clone()));
    ext.apply(ApplyOptions::default()).unwrap();
    ext.apply(ApplyOptions::default()).unwrap();
    ext.apply(ApplyOptions::default()).unwrap();
    let cfg = host.running.lock().unwrap().clone();
    assert_eq!(rule_count(&cfg), 1, "config after 3 applies:\n{cfg}");
}

#[cfg(feature = "watcher")]
#[test]
fn watcher_recompiles_only_after_changes() {
    let (dir, host) = setup();
    let ext = PrismExtension::new(Handle(host.clone()));
    ext.start_watching(50).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(600));
    let idle = host.applies.load(Ordering::SeqCst);
    assert!(
        idle <= 1,
        "watcher applied {idle} times with no file change"
    );

    std::fs::write(
        dir.path().join("20-more.prism.yaml"),
        "rules:\n  $prepend:\n    - DOMAIN,b.example.com,DIRECT\n",
    )
    .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(800));
    let after = host.applies.load(Ordering::SeqCst);
    ext.stop_watching();
    assert!(after > idle, "watcher did not recompile after a change");
    assert!(
        after - idle <= 2,
        "watcher kept recompiling: {} applies",
        after - idle
    );
    let cfg = host.running.lock().unwrap().clone();
    assert_eq!(rule_count(&cfg), 1, "{cfg}");
    assert!(cfg.contains("DOMAIN,b.example.com,DIRECT"), "{cfg}");
}
