//! Protocol conformance tests for the plugin loader (SPEC 4.2 – 4.7).
//!
//! They drive real child processes through `PluginHost`: the bundled
//! calculator plugin, plus small purpose-built plugins that misbehave in each
//! way the host promises to survive. Python 3 is required; the tests skip
//! themselves when it is missing.

use zelt_lib::plugin::manager::PluginStatus;
use zelt_lib::plugin::protocol::Action;
use zelt_lib::plugin::PluginHost;
use zelt_lib::security::CapabilityRegistry;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

const LAUNCHER_VERSION: &str = "0.1.0";

macro_rules! require_python {
    () => {
        if !python_available() {
            eprintln!("skipping: python3 is not available");
            return;
        }
    };
}

fn python_available() -> bool {
    Command::new("python3")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn discover(dir: &Path, confirmed: &[String]) -> PluginHost {
    PluginHost::discover(dir, &CapabilityRegistry::builtin(), LAUNCHER_VERSION, confirmed)
}

fn bundled_plugins() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("plugins")
}

/// A scratch plugins directory containing only a copy of the bundled
/// calculator, so these tests do not depend on whatever else is installed in
/// `src-tauri/plugins`.
fn calculator_root() -> PluginRoot {
    let root = PluginRoot::new();
    let source = bundled_plugins().join("com.example.calculator");
    let target = root.0.join("com.example.calculator");
    fs::create_dir_all(&target).unwrap();
    for file in ["main.py", "manifest.json"] {
        fs::copy(source.join(file), target.join(file)).unwrap();
    }
    root
}

/// A scratch directory holding plugin directories, removed on drop.
struct PluginRoot(PathBuf);

impl PluginRoot {
    fn new() -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "zelt-plugin-test-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    /// Writes a plugin named `id` that answers the trigger `t`. `overrides`
    /// is merged over the manifest; `script` becomes `main.py`.
    fn add(&self, id: &str, overrides: Value, script: &str) -> &Self {
        let dir = self.0.join(id);
        fs::create_dir_all(&dir).unwrap();
        let mut manifest = json!({
            "schema_version": "1",
            "id": id,
            "name": id,
            "version": "1.0.0",
            "entrypoint": ["python3", "main.py"],
            "triggers": ["t"],
            "capabilities": ["stdio:query", "stdio:execute"],
            "timeout_ms": 10_000,
        });
        manifest.as_object_mut().unwrap().extend(overrides.as_object().unwrap().clone());
        fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
        fs::write(dir.join("main.py"), script).unwrap();
        self
    }
}

impl Drop for PluginRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Shared prelude: answers `launcher.initialize`, then hands every other
/// request to `on_request(seq, method, params)`.
fn script(on_request: &str) -> String {
    format!(
        r#"
import json, os, sys, time

def reply(seq, result=None, error=None):
    message = {{"seq": seq, "ok": error is None}}
    if error is None:
        message["result"] = result
    else:
        message["error"] = error
    sys.stdout.write(json.dumps(message) + "\n")
    sys.stdout.flush()

def on_request(seq, method, params):
{}

for line in sys.stdin:
    request = json.loads(line)
    seq, method = request.get("seq"), request.get("method")
    if method == "launcher.initialize":
        reply(seq, {{"methods": ["launcher.query", "launcher.execute"]}})
    elif method == "launcher.shutdown":
        break
    else:
        on_request(seq, method, request.get("params", {{}}))
"#,
        on_request
            .lines()
            .map(|line| format!("    {line}"))
            .collect::<Vec<_>>()
            .join("\n")
    )
}

fn only_status(host: &PluginHost) -> (PluginStatus, Option<String>) {
    let plugins = host.list();
    assert_eq!(plugins.len(), 1, "expected exactly one plugin: {plugins:?}");
    (plugins[0].status, plugins[0].status_detail.clone())
}

// ---------------------------------------------------------------------------
// The bundled calculator
// ---------------------------------------------------------------------------

#[test]
fn bundled_calculator_is_discovered_and_valid() {
    require_python!();
    let root = calculator_root();
    let host = discover(&root.0, &[]);
    assert!(host.rejected().is_empty(), "rejected: {:?}", host.rejected());
    assert!(host.plugins().iter().all(|p| p.manifest.timeout_ms == 15_000));
    let ids: Vec<_> = host.plugins().into_iter().map(|p| p.manifest.id.clone()).collect();
    assert_eq!(ids, ["com.example.calculator"]);
    assert_eq!(only_status(&host).0, PluginStatus::Idle, "plugins start lazily");
}

#[test]
fn calculator_answers_trigger_queries() {
    require_python!();
    let root = calculator_root();
    let host = discover(&root.0, &[]);

    for (query, title, copied) in [
        ("= 2 + 2", "2 + 2 = 4", "4"),
        ("=2+2", "2+2 = 4", "4"),
        ("calc 10 / 4", "10 / 4 = 2.5", "2.5"),
        ("math 2 ** 10", "2 ** 10 = 1024", "1024"),
        ("calc -(3 - 5) * 2", "-(3 - 5) * 2 = 4", "4"),
    ] {
        let outcomes = host.query(query, "test-session");
        assert_eq!(outcomes.len(), 1, "{query}");
        let items = &outcomes[0].items;
        assert_eq!(items.len(), 1, "{query}: {items:?}");
        assert_eq!(items[0].title, title);
        assert_eq!(items[0].action, Action::CopyText { value: copied.into() });
    }
}

#[test]
fn queries_without_a_matching_trigger_do_not_start_the_plugin() {
    require_python!();
    let root = calculator_root();
    let host = discover(&root.0, &[]);
    for query in ["hello", "calculus", "2 + 2", ""] {
        assert!(host.query(query, "s").is_empty(), "{query:?}");
    }
    assert_eq!(only_status(&host).0, PluginStatus::Idle);
}

#[test]
fn calculator_refuses_anything_that_is_not_arithmetic() {
    require_python!();
    let root = calculator_root();
    let host = discover(&root.0, &[]);
    for expression in [
        "__import__('os').system('id')",
        "open('/etc/passwd').read()",
        "(1).__class__",
        "9 ** 9 ** 9",
        "1 / 0",
        "'a' * 5",
        "2 +",
    ] {
        let outcomes = host.query(&format!("= {expression}"), "s");
        assert!(
            outcomes.iter().all(|o| o.items.is_empty()),
            "{expression:?} must not produce a result: {outcomes:?}"
        );
    }
    // The plugin survives bad input.
    assert_eq!(only_status(&host).0, PluginStatus::Running);
}

#[test]
fn plugin_restarts_lazily_after_shutdown() {
    require_python!();
    let root = calculator_root();
    let host = discover(&root.0, &[]);

    assert_eq!(host.query("= 1 + 1", "s")[0].items[0].title, "1 + 1 = 2");
    assert_eq!(only_status(&host).0, PluginStatus::Running);

    let started = Instant::now();
    host.shutdown_all("window_closed");
    assert!(started.elapsed() < Duration::from_millis(1500), "shutdown must be prompt");
    assert_eq!(only_status(&host).0, PluginStatus::Idle);

    assert_eq!(host.query("= 3 + 3", "s")[0].items[0].title, "3 + 3 = 6");
}

// ---------------------------------------------------------------------------
// Misbehaving plugins: each must be contained and disabled, never crash the host
// ---------------------------------------------------------------------------

/// Hangs on the first launch only, like an interpreter starting from a cold
/// disk cache. `initialize` controls which request hangs.
fn slow_first_launch(hang_method: &str) -> String {
    format!(
        r#"
import json, os, sys, time

cold = not os.path.exists("warm")
open("warm", "w").close()

for line in sys.stdin:
    request = json.loads(line)
    seq, method = request.get("seq"), request.get("method")
    if method == "launcher.shutdown":
        break
    if cold and method == "{hang_method}":
        time.sleep(60)
    result = {{"items": [{{"id": "a", "title": "ready", "action": {{"type": "none"}}}}]}}
    sys.stdout.write(json.dumps({{"seq": seq, "ok": True, "result": result}}) + "\n")
    sys.stdout.flush()
"#
    )
}

#[test]
fn a_timed_out_plugin_is_retried_on_the_next_query() {
    require_python!();
    for hang_method in ["launcher.initialize", "launcher.query"] {
        let root = PluginRoot::new();
        root.add("slow", json!({"timeout_ms": 2_000}), &slow_first_launch(hang_method));
        let host = discover(&root.0, &[]);

        let started = Instant::now();
        assert!(host.query("t go", "s").is_empty(), "{hang_method}");
        assert!(started.elapsed() < Duration::from_secs(10), "timeout must be honored");
        assert_eq!(only_status(&host).0, PluginStatus::Idle, "{hang_method}");

        let outcomes = host.query("t again", "s");
        assert_eq!(outcomes.len(), 1, "{hang_method}");
        assert_eq!(outcomes[0].items[0].title, "ready");
        assert_eq!(only_status(&host).0, PluginStatus::Running);
    }
}

#[test]
fn queries_queued_behind_a_timeout_do_not_each_wait_for_it_again() {
    require_python!();
    let root = PluginRoot::new();
    root.add(
        "hang",
        json!({"timeout_ms": 2_000}),
        &script("time.sleep(60)"),
    );
    let host = discover(&root.0, &[]);

    let started = Instant::now();
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| assert!(host.query("t go", "s").is_empty()));
        }
    });
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
}

#[test]
fn a_crashing_plugin_is_disabled() {
    require_python!();
    let root = PluginRoot::new();
    root.add("crash", json!({}), "import sys\nsys.exit(3)\n");
    let host = discover(&root.0, &[]);

    assert!(host.query("t go", "s").is_empty());
    let (status, detail) = only_status(&host);
    assert_eq!(status, PluginStatus::Unavailable);
    assert!(detail.unwrap().contains("exited"));
}

#[test]
fn protocol_violations_are_disabled() {
    require_python!();
    let root = PluginRoot::new();
    root.add(
        "garbage",
        json!({}),
        &script("sys.stdout.write('this is not json\\n')\nsys.stdout.flush()"),
    );
    let host = discover(&root.0, &[]);

    assert!(host.query("t go", "s").is_empty());
    let (status, detail) = only_status(&host);
    assert_eq!(status, PluginStatus::Unavailable);
    assert!(detail.unwrap().contains("protocol violation"));
}

#[test]
fn output_over_one_megabyte_is_cut_off() {
    require_python!();
    let root = PluginRoot::new();
    root.add(
        "flood",
        json!({"timeout_ms": 5000}),
        &script(
            "for _ in range(40):\n    sys.stdout.write(json.dumps({'event': 'noise', 'seq': None, 'payload': 'x' * 50000}) + '\\n')\nsys.stdout.flush()",
        ),
    );
    let host = discover(&root.0, &[]);

    assert!(host.query("t go", "s").is_empty());
    let (status, detail) = only_status(&host);
    assert_eq!(status, PluginStatus::Unavailable);
    assert!(detail.unwrap().contains("exceeded"));
}

#[test]
fn a_single_oversized_line_is_cut_off() {
    require_python!();
    let root = PluginRoot::new();
    // 3 MB with no newline: memory use must stay bounded and the plugin must be dropped.
    root.add(
        "giant",
        json!({"timeout_ms": 10_000}),
        &script("sys.stdout.write('x' * 3000000)\nsys.stdout.flush()\ntime.sleep(30)"),
    );
    let host = discover(&root.0, &[]);

    assert!(host.query("t go", "s").is_empty());
    let (status, detail) = only_status(&host);
    assert_eq!(status, PluginStatus::Unavailable);
    assert!(detail.unwrap().contains("exceeded"));
}

#[test]
fn an_error_response_does_not_disable_the_plugin() {
    require_python!();
    let root = PluginRoot::new();
    root.add(
        "grumpy",
        json!({}),
        &script("reply(seq, error={'code': -32603, 'message': 'try later'})"),
    );
    let host = discover(&root.0, &[]);

    assert!(host.query("t go", "s").is_empty());
    assert_eq!(only_status(&host).0, PluginStatus::Running);
}

#[test]
fn invalid_items_are_dropped_and_max_results_is_enforced() {
    require_python!();
    let root = PluginRoot::new();
    let good = |n: u32| {
        format!("{{'id': 'ok{n}', 'title': 'good {n}', 'action': {{'type': 'none'}}}}")
    };
    let on_request = format!(
        "reply(seq, {{'items': [\n  {}, {},\n  {{'id': 'no-action', 'title': 'bad'}},\n  {{'id': 'long', 'title': 'x' * 500, 'action': {{'type': 'none'}}}},\n  {{'id': 'weird', 'title': 'bad', 'action': {{'type': 'format_disk'}}}},\n  {{'id': '', 'title': 'no id', 'action': {{'type': 'none'}}}},\n  {}, {},\n]}})",
        good(1), good(2), good(3), good(4)
    );
    root.add("messy", json!({"max_results": 3}), &script(&on_request));
    let host = discover(&root.0, &[]);

    let outcomes = host.query("t go", "s");
    let titles: Vec<_> = outcomes[0].items.iter().map(|i| i.title.as_str()).collect();
    assert_eq!(titles, ["good 1", "good 2", "good 3"]);
    assert_eq!(only_status(&host).0, PluginStatus::Running);
}

// ---------------------------------------------------------------------------
// Sandbox policy
// ---------------------------------------------------------------------------

#[test]
fn plugins_get_a_minimal_environment() {
    require_python!();
    std::env::set_var("LAUNCHER_TEST_SECRET", "hunter2");

    let root = PluginRoot::new();
    root.add(
        "envdump",
        json!({}),
        &script(
            "reply(seq, {'items': [{'id': 'env', 'title': ','.join(sorted(os.environ)), \
             'subtitle': os.environ.get('LAUNCHER_PLUGIN_ID', ''), 'action': {'type': 'none'}}]})",
        ),
    );
    let host = discover(&root.0, &[]);

    let outcomes = host.query("t go", "s");
    let item = &outcomes[0].items[0];
    let names: Vec<_> = item.title.split(',').collect();
    assert!(!names.contains(&"LAUNCHER_TEST_SECRET"), "host environment leaked: {names:?}");
    assert!(names.contains(&"LAUNCHER_PLUGIN_ID"), "{names:?}");
    assert_eq!(item.subtitle.as_deref(), Some("envdump"));
    // Allowed: PATH, HOME, LAUNCHER_PLUGIN_ID. Python itself may add LC_CTYPE
    // when it coerces the C locale.
    for name in names {
        assert!(
            ["PATH", "HOME", "LAUNCHER_PLUGIN_ID", "LC_CTYPE"].contains(&name),
            "unexpected variable {name:?}"
        );
    }
}

#[test]
fn unsandboxed_plugins_need_user_confirmation() {
    require_python!();
    let root = PluginRoot::new();
    let answer = script(
        "reply(seq, {'items': [{'id': 'a', 'title': 'hello', 'action': {'type': 'none'}}]})",
    );
    root.add("loose", json!({"sandbox": "none"}), &answer);

    let unconfirmed = discover(&root.0, &[]);
    assert!(unconfirmed.query("t go", "s").is_empty());
    let (status, detail) = only_status(&unconfirmed);
    assert_eq!(status, PluginStatus::Unavailable);
    assert!(detail.unwrap().contains("confirmed_unsandboxed_plugins"));

    let confirmed = discover(&root.0, &["loose".to_string()]);
    assert_eq!(confirmed.query("t go", "s")[0].items[0].title, "hello");
}

#[test]
fn plugin_handle_requires_the_execute_capability() {
    require_python!();
    let root = PluginRoot::new();
    root.add("noexec", json!({"capabilities": ["stdio:query"]}), &script("reply(seq, {})"));
    let host = discover(&root.0, &[]);

    let item = serde_json::from_value(json!({
        "id": "a", "title": "t", "action": {"type": "plugin_handle"}
    }))
    .unwrap();
    let error = host.execute("noexec", &item, "s", &json!({})).unwrap_err();
    assert!(error.contains("capability denied"), "{error}");
}

// ---------------------------------------------------------------------------
// Discovery
// ---------------------------------------------------------------------------

#[test]
fn invalid_and_duplicate_plugins_are_rejected_without_affecting_good_ones() {
    require_python!();
    let root = PluginRoot::new();
    let ok = script("reply(seq, {'items': []})");
    root.add("good", json!({}), &ok);
    root.add("shelly", json!({"entrypoint": ["python3", "main.py; rm -rf /"]}), &ok);
    root.add("unknown-cap", json!({"capabilities": ["root:everything"]}), &ok);
    // A directory named differently but declaring the same id as `good`.
    root.add("zz-copy", json!({"id": "good"}), &ok);
    // A directory without a manifest is not a plugin and is not reported.
    fs::create_dir_all(root.0.join("not-a-plugin")).unwrap();

    let host = discover(&root.0, &[]);
    let loaded: Vec<_> = host.plugins().into_iter().map(|p| p.manifest.id.clone()).collect();
    assert_eq!(loaded, ["good"]);

    let reasons: Vec<_> = host.rejected().iter().map(|r| r.error.as_str()).collect();
    assert_eq!(reasons.len(), 3, "{reasons:?}");
    assert!(reasons.iter().any(|r| r.contains("metacharacters")));
    assert!(reasons.iter().any(|r| r.contains("unknown capability")));
    assert!(reasons.iter().any(|r| r.contains("duplicate")));
}

#[test]
fn a_missing_plugins_directory_is_not_fatal() {
    let host = discover(Path::new("/definitely/not/a/real/dir"), &[]);
    assert_eq!(host.plugins().len(), 0);
    assert!(host.query("= 1", "s").is_empty());
}
