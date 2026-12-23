//! End-to-end behavior of every documented DSL feature through
//! `PrismExtension::apply`, as a GUI host would drive it.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

use clash_prism_extension::{ApplyOptions, ApplyStatus, PrismEvent, PrismExtension, PrismHost};

struct Host {
    running: Mutex<String>,
    workspace: PathBuf,
    ssid: Option<String>,
    profile: Option<String>,
    vars: HashMap<String, String>,
}

impl PrismHost for Host {
    fn read_running_config(&self) -> Result<String, String> {
        Ok(self.running.lock().unwrap().clone())
    }
    fn apply_config(&self, config: &str) -> Result<ApplyStatus, String> {
        *self.running.lock().unwrap() = config.to_string();
        Ok(ApplyStatus {
            files_saved: true,
            hot_reload_success: true,
            message: String::new(),
            restarted: false,
        })
    }
    fn get_prism_workspace(&self) -> Result<PathBuf, String> {
        Ok(self.workspace.clone())
    }
    fn notify(&self, _e: PrismEvent) {}
    fn get_ssid(&self) -> Option<String> {
        self.ssid.clone()
    }
    fn get_current_profile(&self) -> Option<String> {
        self.profile.clone()
    }
    fn get_variables(&self) -> HashMap<String, String> {
        self.vars.clone()
    }
}

const BASE: &str = r#"
port: 7890
dns: {enable: false, nameserver: [1.1.1.1]}
proxies:
  - {name: "US 01", type: ss, server: us1.example.net, port: 443, cipher: aes-128-gcm, password: x}
  - {name: "US 02", type: vmess, server: us2.example.net, port: 443, uuid: 00000000-0000-0000-0000-000000000000}
  - {name: "HK 01", type: ss, server: hk1.example.net, port: 443, cipher: aes-128-gcm, password: x}
proxy-groups:
  - {name: Proxy, type: select, proxies: ["US 01", "US 02", "HK 01"]}
rules:
  - DOMAIN,old.example.com,DIRECT
  - MATCH,Proxy
"#;

fn run(files: &[(&str, &str)], tweak: impl FnOnce(&mut Host)) -> serde_json::Value {
    let dir = tempfile::tempdir().unwrap();
    for (name, body) in files {
        std::fs::write(dir.path().join(name), body).unwrap();
    }
    let mut host = Host {
        running: Mutex::new(BASE.to_string()),
        workspace: dir.path().to_path_buf(),
        ssid: None,
        profile: None,
        vars: HashMap::new(),
    };
    tweak(&mut host);
    let ext = PrismExtension::new(host);
    let result = ext.apply(ApplyOptions::default()).unwrap();
    serde_yaml_ng::from_str(&result.output_config).unwrap()
}

fn rules(v: &serde_json::Value) -> Vec<String> {
    v["rules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r.as_str().unwrap().to_string())
        .collect()
}
fn names(v: &serde_json::Value) -> Vec<String> {
    v["proxies"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn prepend_append_filter_remove() {
    let v = run(
        &[(
            "a.prism.yaml",
            "proxies:\n  $filter: \"p.type == 'ss'\"\n  $remove: \"p.name.startsWith('HK')\"\nrules:\n  $prepend:\n    - DOMAIN,first.example,DIRECT\n  $append:\n    - DOMAIN,last.example,DIRECT\n",
        )],
        |_| {},
    );
    assert_eq!(names(&v), vec!["US 01"]);
    let r = rules(&v);
    assert_eq!(r.first().unwrap(), "DOMAIN,first.example,DIRECT");
    assert_eq!(r.last().unwrap(), "DOMAIN,last.example,DIRECT");
}

#[test]
fn transform_default_override_merge() {
    let v = run(
        &[(
            "a.prism.yaml",
            "proxies:\n  $transform: \"{...p, name: p.name + ' [x]'}\"\ndns:\n  enable: true\n  $default:\n    ipv6: false\n    enable: false\nprofile:\n  $default:\n    store-selected: true\ntun:\n  $override:\n    enable: true\n",
        )],
        |_| {},
    );
    assert!(
        names(&v).iter().all(|n| n.ends_with(" [x]")),
        "{:?}",
        names(&v)
    );
    assert_eq!(v["dns"]["enable"], true);
    // $default 以整个字段为单位：dns 已存在，所以不补 ipv6
    assert!(v["dns"].get("ipv6").is_none());
    assert_eq!(v["dns"]["nameserver"][0], "1.1.1.1");
    assert_eq!(v["tun"]["enable"], true);
    assert_eq!(v["profile"]["store-selected"], true);
}

#[test]
fn when_enabled_false_skips_file() {
    let v = run(
        &[(
            "a.prism.yaml",
            "__when__:\n  enabled: false\nrules:\n  $prepend:\n    - DOMAIN,off.example,DIRECT\n",
        )],
        |_| {},
    );
    assert!(!rules(&v).iter().any(|r| r.contains("off.example")));
}

#[test]
fn when_ssid_and_profile() {
    let body =
        "__when__:\n  ssid: Office\nrules:\n  $prepend:\n    - DOMAIN,office.example,DIRECT\n";
    let off = run(&[("a.prism.yaml", body)], |h| h.ssid = Some("Home".into()));
    assert!(!rules(&off).iter().any(|r| r.contains("office.example")));
    let on = run(&[("a.prism.yaml", body)], |h| {
        h.ssid = Some("Office".into())
    });
    assert!(rules(&on).iter().any(|r| r.contains("office.example")));

    let pbody = "__when__:\n  profile: \"/^work-/\"\nrules:\n  $prepend:\n    - DOMAIN,work.example,DIRECT\n";
    let p_on = run(&[("a.prism.yaml", pbody)], |h| {
        h.profile = Some("work-main".into())
    });
    assert!(rules(&p_on).iter().any(|r| r.contains("work.example")));
    let p_off = run(&[("a.prism.yaml", pbody)], |h| {
        h.profile = Some("home".into())
    });
    assert!(!rules(&p_off).iter().any(|r| r.contains("work.example")));
}

#[test]
fn when_platform() {
    let here = std::env::consts::OS;
    let here = if here == "macos" { "macos" } else { here };
    let other = if here == "windows" {
        "linux"
    } else {
        "windows"
    };
    let yes = run(
        &[(
            "a.prism.yaml",
            &format!(
                "__when__:\n  platform: {here}\nrules:\n  $prepend:\n    - DOMAIN,plat.example,DIRECT\n"
            ),
        )],
        |_| {},
    );
    assert!(rules(&yes).iter().any(|r| r.contains("plat.example")));
    let no = run(
        &[(
            "a.prism.yaml",
            &format!(
                "__when__:\n  platform: {other}\nrules:\n  $prepend:\n    - DOMAIN,plat.example,DIRECT\n"
            ),
        )],
        |_| {},
    );
    assert!(!rules(&no).iter().any(|r| r.contains("plat.example")));
}

#[test]
fn rule_level_when() {
    let v = run(
        &[(
            "a.prism.yaml",
            "rules:\n  $prepend:\n    - __when__: {enabled: false}\n      __rule__: DOMAIN,never.example,DIRECT\n    - __when__: {enabled: true}\n      __rule__: DOMAIN,always.example,DIRECT\n",
        )],
        |_| {},
    );
    let r = rules(&v);
    assert!(
        r.iter().any(|x| x == "DOMAIN,always.example,DIRECT"),
        "{r:?}"
    );
    assert!(!r.iter().any(|x| x.contains("never.example")), "{r:?}");
}

#[test]
fn vars_from_file_and_host() {
    let body = "__vars__:\n  target: DIRECT\n  host: a.example\nrules:\n  $prepend:\n    - DOMAIN,{{host}},{{target}}\n";
    let v = run(&[("a.prism.yaml", body)], |_| {});
    assert!(
        rules(&v).contains(&"DOMAIN,a.example,DIRECT".to_string()),
        "{:?}",
        rules(&v)
    );
    let v2 = run(&[("a.prism.yaml", body)], |h| {
        h.vars.insert("target".into(), "Proxy".into());
    });
    assert!(
        rules(&v2).contains(&"DOMAIN,a.example,Proxy".to_string()),
        "{:?}",
        rules(&v2)
    );
}

#[test]
fn after_orders_files() {
    // b declares it runs after z; both prepend, so the later one ends up first.
    let v = run(
        &[
            (
                "b.prism.yaml",
                "__after__: z\nrules:\n  $prepend:\n    - DOMAIN,b.example,DIRECT\n",
            ),
            (
                "z.prism.yaml",
                "rules:\n  $prepend:\n    - DOMAIN,z.example,DIRECT\n",
            ),
        ],
        |_| {},
    );
    let r = rules(&v);
    let ib = r.iter().position(|x| x.contains("b.example")).unwrap();
    let iz = r.iter().position(|x| x.contains("z.example")).unwrap();
    assert!(
        ib < iz,
        "b should run after z and therefore be prepended in front: {r:?}"
    );
}

#[test]
fn multiple_files_all_apply() {
    let v = run(
        &[
            (
                "10-a.prism.yaml",
                "rules:\n  $prepend:\n    - DOMAIN,a.example,DIRECT\n",
            ),
            (
                "20-b.prism.yaml",
                "rules:\n  $prepend:\n    - DOMAIN,b.example,DIRECT\n",
            ),
        ],
        |_| {},
    );
    let r = rules(&v);
    assert!(r.iter().any(|x| x.contains("a.example")) && r.iter().any(|x| x.contains("b.example")));
}
