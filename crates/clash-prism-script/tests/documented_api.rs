//! Every function listed in the script API docs, called the way the docs show it.

use clash_prism_script::ScriptRuntime;
use serde_json::json;

fn base() -> serde_json::Value {
    json!({
        "proxies": [
            {"name": "US 01", "type": "ss", "server": "a", "port": 1},
            {"name": "US 02", "type": "vmess", "server": "b", "port": 2},
            {"name": "HK 01", "type": "ss", "server": "c", "port": 3},
            {"name": "HK 01", "type": "ss", "server": "c", "port": 3}
        ],
        "proxy-groups": [{"name": "Proxy", "type": "select", "proxies": ["US 01"]}],
        "rules": ["DOMAIN,x.example,DIRECT", "DOMAIN,x.example,DIRECT", "MATCH,Proxy"]
    })
}

/// Runs a script and applies the patches it produced, returning the result config.
fn run(script: &str) -> serde_json::Value {
    let rt = ScriptRuntime::new();
    rt.validate(script).unwrap();
    let r = rt.execute(script, "t.js", &base());
    assert!(
        r.success,
        "script failed: {:?}\nlogs: {:?}",
        r.error, r.logs
    );
    clash_prism_core::executor::PatchExecutor::new()
        .execute_owned(base(), &r.patches)
        .unwrap()
}

fn rules(v: &serde_json::Value) -> Vec<&str> {
    v["rules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect()
}

#[test]
fn rules_prepend_append_insert_variadic_and_array() {
    let v = run(r#"
        utils.rules.prepend("DOMAIN,a.example,DIRECT", "DOMAIN,b.example,DIRECT");
        utils.rules.append("DOMAIN,z.example,DIRECT");
        utils.rules.insertAt(1, ["DOMAIN,i.example,DIRECT"]);
    "#);
    let r = rules(&v);
    assert_eq!(
        &r[..3],
        &[
            "DOMAIN,a.example,DIRECT",
            "DOMAIN,i.example,DIRECT",
            "DOMAIN,b.example,DIRECT"
        ],
        "{r:?}"
    );
    assert_eq!(*r.last().unwrap(), "DOMAIN,z.example,DIRECT");
}

#[test]
fn rules_remove_and_dedupe() {
    let v = run(r#"
        utils.rules.deduplicate();
        utils.rules.remove(r => r.startsWith("MATCH"));
    "#);
    assert_eq!(rules(&v), vec!["DOMAIN,x.example,DIRECT"]);
}

#[test]
fn proxies_filter_rename_remove_sort_dedupe_groupby() {
    let v = run(r#"
        utils.proxies.deduplicate();
        utils.proxies.rename("^US", "United States");
        utils.proxies.remove(p => p.type === "vmess");
        utils.proxies.sort("name");
        const g = utils.proxies.groupBy("^(\\w+)");
        log.info(JSON.stringify(Object.keys(g)));
        const kept = utils.proxies.filter(p => p.type === "ss");
        log.info("kept " + kept.length);
    "#);
    let names: Vec<&str> = v["proxies"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["HK 01", "United States 01"], "{names:?}");
}

#[test]
fn groups_api() {
    let v = run(r#"
        utils.groups.addProxy("Proxy", "US 02", "HK 01");
        utils.groups.removeProxy("Proxy", "US 01");
        utils.groups.create({name: "Auto", type: "url-test", proxies: ["US 01"]});
        const g = utils.groups.get("Proxy");
        if (!g) throw new Error("groups.get returned nothing");
    "#);
    let groups = v["proxy-groups"].as_array().unwrap();
    let proxy = groups.iter().find(|g| g["name"] == "Proxy").unwrap();
    assert_eq!(proxy["proxies"], json!(["US 02", "HK 01"]));
    assert!(groups.iter().any(|g| g["name"] == "Auto"));
    let v2 = run(r#"utils.groups.remove("Proxy");"#);
    assert!(
        !v2["proxy-groups"]
            .as_array()
            .unwrap()
            .iter()
            .any(|g| g["name"] == "Proxy")
    );
}

#[test]
fn config_get_set_and_env_log_store() {
    let v = run(r#"
        const mode = config.get("mode");
        config.set("log-level", "debug");
        log.info(env.platform + " " + env.coreType);
        store.set("k", "v");
        if (store.get("k") !== "v") throw new Error("store");
        if (!utils.match("a*", "abc")) throw new Error("match");
        if (!utils.includes(["a", "b"], "b")) throw new Error("includes");
    "#);
    assert_eq!(v["log-level"], "debug");
}

/// main(config) 模式：直接修改 config 与 utils.* 混用，两者的修改都要保留。
#[test]
fn main_mode_mixes_direct_edits_and_utils() {
    let rt = ScriptRuntime::new();
    let w = rt.execute_with_write(
        r#"function main(config) {
            config.rules.unshift("DOMAIN,direct.example,DIRECT");
            utils.rules.prepend("DOMAIN,utils.example,DIRECT");
            config["mixed-port"] = 7891;
            utils.proxies.remove(p => p.type === "vmess");
            return config;
        }"#,
        "m.js",
        &base(),
    );
    assert!(w.success, "{:?}", w.error);
    let v = w.modified_config.unwrap();
    let r = rules(&v);
    assert_eq!(
        &r[..2],
        &[
            "DOMAIN,utils.example,DIRECT",
            "DOMAIN,direct.example,DIRECT"
        ],
        "{r:?}"
    );
    assert_eq!(v["mixed-port"], 7891);
    assert!(
        !v["proxies"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["type"] == "vmess")
    );
}

/// f.call / f.apply 在沙箱里必须可用（递归深度钩子曾让它们互相调用、栈溢出）。
#[test]
fn call_and_apply_work() {
    let rt = ScriptRuntime::new();
    let r = rt.execute(
        "function f(a, b) { return a + b; }\nif (f.call(null, 1, 2) !== 3) throw new Error('call');\nif (Math.max.apply(null, [1, 5, 2]) !== 5) throw new Error('apply');\n[1,2].forEach(function(x){ log.info(String(x)); });",
        "c.js",
        &base(),
    );
    assert!(r.success, "{:?}", r.error);
}

/// 递归深度限制仍然生效。
#[test]
fn deep_recursion_is_still_limited() {
    let rt = ScriptRuntime::new();
    let r = rt.execute(
        "function f(n) { return f.call(null, n + 1); } f(0);",
        "r.js",
        &base(),
    );
    assert!(!r.success);
}

/// patch.add 的数组值必须保持为数组（曾被转换成 {"0": ...} 对象）。
#[test]
fn patch_add_array_value_stays_array() {
    let v =
        run(r#"patch.add({ path: "rules", op: "prepend", value: ["DOMAIN,p.example,DIRECT"] });"#);
    assert_eq!(rules(&v)[0], "DOMAIN,p.example,DIRECT", "{:?}", v["rules"]);
}

/// rename 同步更新代理组与规则中的引用。
#[test]
fn rename_updates_group_and_rule_references() {
    let rt = ScriptRuntime::new();
    let cfg = json!({
        "proxies": [{"name": "US 01", "type": "ss"}],
        "proxy-groups": [{"name": "Proxy", "type": "select", "proxies": ["US 01", "DIRECT"]}],
        "rules": ["DOMAIN,a.example,US 01", "IP-CIDR,1.1.1.1/32,US 01,no-resolve", "MATCH,Proxy"]
    });
    let w = rt.execute_with_write(
        "function main(config) { utils.proxies.rename('^US', 'United States'); return config; }",
        "r.js",
        &cfg,
    );
    assert!(w.success, "{:?}", w.error);
    let v = w.modified_config.unwrap();
    assert_eq!(v["proxies"][0]["name"], "United States 01");
    assert_eq!(
        v["proxy-groups"][0]["proxies"],
        json!(["United States 01", "DIRECT"])
    );
    assert_eq!(v["rules"][0], "DOMAIN,a.example,United States 01");
    assert_eq!(
        v["rules"][1],
        "IP-CIDR,1.1.1.1/32,United States 01,no-resolve"
    );
}
