use std::collections::{HashMap, HashSet};

use crate::manifest::ToolManifest;

fn is_secret_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    [
        "KEY",
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "CREDENTIAL",
        "AUTH",
    ]
    .iter()
    .any(|part| upper.contains(part))
}

pub fn child_env_for(
    inherit_env: &[String],
    extra: &HashMap<String, String>,
) -> Vec<(String, String)> {
    let allowed: HashSet<String> = inherit_env
        .iter()
        .map(|name| name.trim().to_ascii_uppercase())
        .filter(|name| !name.is_empty())
        .collect();
    let mut env = Vec::new();
    for (key, value) in std::env::vars() {
        let upper = key.to_ascii_uppercase();
        if is_secret_name(&key) && !allowed.contains(&upper) {
            continue;
        }
        env.push((key, value));
    }
    for (key, value) in extra {
        env.push((key.clone(), value.clone()));
    }
    env
}

pub(crate) fn child_env(manifest: &ToolManifest) -> Vec<(String, String)> {
    child_env_for(&manifest.inherit_env, &manifest.env)
}
