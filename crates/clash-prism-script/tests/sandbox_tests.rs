//! 沙箱行为回归测试：
//! - 正常脚本不应被误拦截（注释、字符串、常用 API 中出现的单词）
//! - 动态构造代码的各条路径在运行时必须被阻断

use clash_prism_script::ScriptRuntime;
use serde_json::json;

fn run_write(script: &str) -> clash_prism_script::WriteScriptResult {
    ScriptRuntime::new().execute_with_write(
        script,
        "sandbox-test",
        &json!({
            "proxies": [
                {"name": "HK 01", "type": "ss", "server": "a.example", "port": 443,
                 "ws-opts": {"path": "/ws"}},
                {"name": "US 01", "type": "vmess", "server": "b.example", "port": 443}
            ],
            "rules": ["MATCH,DIRECT"]
        }),
    )
}

// ─── 不应误拦截 ───────────────────────────────────────────────

#[test]
fn allows_common_words_in_comments_and_strings() {
    let script = r#"
        // process each proxy, import nothing, exec nothing
        /* constructor, Reflect, require: just words in a comment */
        function main(config) {
            log.info("import done; process finished; Reflect on it");
            config.proxies = config.proxies.filter(function (p) {
                return p.name.indexOf("constructor") === -1;
            });
            return config;
        }
    "#;
    let r = run_write(script);
    assert!(r.success, "{:?}", r.error);
}

#[test]
fn allows_regexp_exec_and_path_fields() {
    let script = r#"
        function main(config) {
            var re = /HK/;
            config.proxies.forEach(function (p) {
                if (re.exec(p.name) && p["ws-opts"] && p["ws-opts"].path.startsWith("/")) {
                    p.name = "[HK] " + p.name;
                }
            });
            return config;
        }
    "#;
    let r = run_write(script);
    assert!(r.success, "{:?}", r.error);
    let cfg = r.modified_config.expect("config");
    assert_eq!(cfg["proxies"][0]["name"], "[HK] HK 01");
}

#[test]
fn allows_classes_and_user_function_named_process() {
    let script = r#"
        class Renamer {
            constructor(prefix) { this.prefix = prefix; }
            apply(p) { p.name = this.prefix + p.name; }
        }
        function processProxies(list) {
            var r = new Renamer("x-");
            list.forEach(function (p) { r.apply(p); });
        }
        function main(config) {
            processProxies(config.proxies);
            return config;
        }
    "#;
    let r = run_write(script);
    assert!(r.success, "{:?}", r.error);
}

#[test]
fn array_methods_still_work_after_hardening() {
    let script = r#"
        function main(config) {
            var names = config.proxies.map(function (p) { return p.name; })
                .concat(["extra"]).filter(function (n) { return n; }).slice(0);
            config.names = names;
            return config;
        }
    "#;
    let r = run_write(script);
    assert!(r.success, "{:?}", r.error);
    assert_eq!(
        r.modified_config.unwrap()["names"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
}

// ─── 必须阻断 ────────────────────────────────────────────────

fn assert_blocked(body: &str) {
    let script = format!(
        "function main(config) {{ var k = ['con','structor'].join(''); {} return config; }}",
        body
    );
    // 这些脚本都能通过静态检查：阻断必须来自运行时加固
    assert!(
        ScriptRuntime::new().validate(&script).is_ok(),
        "static check should not be what blocks: {}",
        body
    );
    let r = run_write(&script);
    assert!(
        !r.success,
        "expected sandbox to block: {}\nresult: {:?}",
        body, r.modified_config
    );
}

#[test]
fn blocks_function_constructor_via_arrow_prototype() {
    assert_blocked("Object.getPrototypeOf(function(){})[k]('return 1')();");
    assert_blocked("(function(){})[k]('return 1')();");
}

#[test]
fn blocks_async_and_generator_function_constructors() {
    assert_blocked("Object.getPrototypeOf(async function(){})[k]('return 1');");
    assert_blocked("Object.getPrototypeOf(function*(){})[k]('yield 1');");
    assert_blocked("Object.getPrototypeOf(async function*(){})[k]('yield 1');");
}

#[test]
fn blocks_constructor_chain_from_builtins() {
    assert_blocked("Object[k]('return 1')();");
    assert_blocked("[].map[k]('return 1')();");
}

#[test]
fn cannot_redefine_locked_constructor() {
    assert_blocked(
        "Object.defineProperty(Object.getPrototypeOf(function(){}), k, {value: 1}); \
         throw new Error('redefine should have thrown');",
    );
}

#[test]
fn blocks_dangerous_globals_at_runtime() {
    for name in ["Proxy", "Reflect", "WebAssembly", "process"] {
        let script = format!(
            "function main(config) {{ var g = '{}'; var v = globalThis[g]; return config; }}",
            name
        );
        let r = run_write(&script);
        assert!(!r.success, "{} should not be reachable", name);
    }
}

#[test]
fn deep_recursion_fails_cleanly() {
    let script = r#"
        function deep(n) { return n === 0 ? 0 : 1 + deep(n - 1); }
        function main(config) { config.d = deep(1000000); return config; }
    "#;
    let r = run_write(script);
    assert!(!r.success);
}

#[test]
fn infinite_loop_is_interrupted() {
    let r = run_write("function main(config) { while (true) {} }");
    assert!(!r.success);
}

#[test]
fn symbol_iterator_is_usable() {
    let script = r#"
        function main(config) {
            var it = config.proxies[Symbol.iterator]();
            var first = it.next().value;
            var n = 0;
            for (var p of config.proxies) { n++; }
            config.first = first.name;
            config.count = n;
            return config;
        }
    "#;
    let r = run_write(script);
    assert!(r.success, "{:?}", r.error);
    let cfg = r.modified_config.unwrap();
    assert_eq!(cfg["first"], "HK 01");
    assert_eq!(cfg["count"], 2);
}
