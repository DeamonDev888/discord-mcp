//! Schémas du contrat MCP avec validation stricte (« punitive ») des arguments.

use crate::js;
use litemcp::zod::{Issues, Path, Schema};
use regex::Regex;
use serde_json::{Map, Value};
use std::{collections::HashMap, sync::{LazyLock, Mutex}};

static REGEX_CACHE: LazyLock<Mutex<HashMap<String, Regex>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

pub struct ContractSchema(Value);

impl ContractSchema {
    pub fn new(schema: Value) -> Self {
        Self(schema)
    }

    /// Suit un `$ref` interne (`#/properties/...`).
    fn resolve<'a>(&'a self, node: &'a Value) -> &'a Value {
        node["$ref"].as_str().and_then(|r| self.0.pointer(r.strip_prefix('#')?)).unwrap_or(node)
    }

    fn fill(&self, node: &Value, value: &mut Value) {
        let node = self.resolve(node);
        match value {
            Value::Object(map) => {
                for (key, prop) in props(node) {
                    let default = prop.get("default").or_else(|| self.resolve(prop).get("default"));
                    if let (false, Some(d)) = (map.contains_key(key), default) {
                        map.insert(key.clone(), d.clone());
                    }
                    if let Some(child) = map.get_mut(key) {
                        self.fill(prop, child);
                    }
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|i| self.fill(&node["items"], i)),
            _ => {}
        }
    }

    fn check(&self, node: &Value, value: &Value, path: &str, out: &mut Vec<String>) {
        let node = self.resolve(node);
        if let Some(any) = node["anyOf"].as_array() {
            let ok = any.iter().any(|n| {
                let mut sub = Vec::new();
                self.check(n, value, path, &mut sub);
                sub.is_empty()
            });
            if !ok {
                out.push(format!("{path}: Invalid input"));
            }
            return;
        }
        if let Some(const_val) = node.get("const") {
            if value != const_val {
                out.push(format!("{path}: Expected '{}', received '{}'", plain(const_val), plain(value)));
            }
            return;
        }
        if let Some(options) = node["enum"].as_array() {
            if !options.contains(value) {
                let list: Vec<_> = options.iter().map(|o| format!("'{}'", plain(o))).collect();
                let list = list.join(" | ");
                out.push(if value.is_string() {
                    format!("{path}: Invalid enum value. Expected {list}, received '{}'", plain(value))
                } else {
                    format!("{path}: Expected {list}, received {}", kind(value))
                });
            }
            return;
        }
        if let Some(expected) = node["type"].as_str() {
            let actual = kind(value);
            let ok = match expected {
                "integer" => value.as_i64().is_some() || value.as_u64().is_some()
                    || value.as_f64().is_some_and(|f| f.is_finite() && f.fract() == 0.0),
                _ => expected == actual,
            };
            if !ok {
                out.push(format!("{path}: Expected {expected}, received {actual}"));
                return;
            }
        }
        match value {
            Value::String(s) => {
                let len = js::len(s) as u64;
                if let Some(min) = node["minLength"].as_u64().filter(|m| len < *m) {
                    out.push(format!("{path}: String must contain at least {min} character(s)"));
                }
                if let Some(max) = node["maxLength"].as_u64().filter(|m| len > *m) {
                    out.push(format!("{path}: String must contain at most {max} character(s)"));
                }
                if let Some(pat) = node["pattern"].as_str()
                    && !matches_pattern(pat, s)
                {
                    out.push(format!("{path}: Invalid format (expected pattern `{pat}`, received `{s}`)"));
                }
            }
            Value::Number(n) => {
                let n = n.as_f64().unwrap_or(f64::NAN);
                if let Some(min) = node["minimum"].as_f64().filter(|m| n < *m) {
                    out.push(format!("{path}: Number must be greater than or equal to {min}"));
                }
                if let Some(max) = node["maximum"].as_f64().filter(|m| n > *m) {
                    out.push(format!("{path}: Number must be less than or equal to {max}"));
                }
            }
            Value::Array(items) => {
                if let Some(min) = node["minItems"].as_u64().filter(|m| (items.len() as u64) < *m) {
                    out.push(format!("{path}: Array must contain at least {min} element(s)"));
                }
                if let Some(max) = node["maxItems"].as_u64().filter(|m| items.len() as u64 > *m) {
                    out.push(format!("{path}: Array must contain at most {max} element(s)"));
                }
                for (i, item) in items.iter().enumerate() {
                    self.check(&node["items"], item, &join(path, &i.to_string()), out);
                }
            }
            Value::Object(map) => {
                // Rejet punitif des clés inconnues dès que additionalProperties == false.
                if node.get("additionalProperties") == Some(&Value::Bool(false))
                    && let Some(declared) = node["properties"].as_object()
                {
                    let mut unknown: Vec<&str> = map
                        .keys()
                        .filter(|k| !declared.contains_key(*k))
                        .map(String::as_str)
                        .collect();
                    if !unknown.is_empty() {
                        unknown.sort_unstable();
                        let list = unknown.iter().map(|k| format!("'{k}'")).collect::<Vec<_>>().join(", ");
                        if path.is_empty() {
                            out.push(format!("Unrecognized key(s) in object: {list}"));
                        } else {
                            out.push(format!("{path}: Unrecognized key(s) in object: {list}"));
                        }
                    }
                }
                for (key, prop) in props(node) {
                    let required = node["required"].as_array().is_some_and(|r| r.iter().any(|k| k == key));
                    match map.get(key) {
                        Some(v) => self.check(prop, v, &join(path, key), out),
                        None if required => out.push(format!("{}: Required", join(path, key))),
                        None => {}
                    }
                }
                // Règles conditionnelles (`allOf` / `if` / `then`), notamment requis par `action`.
                if let Some(rules) = node["allOf"].as_array() {
                    for rule in rules {
                        if let (Some(cond), Some(then_node)) = (rule.get("if"), rule.get("then")) {
                            let mut sub = Vec::new();
                            self.check(cond, value, path, &mut sub);
                            if sub.is_empty() {
                                self.check(then_node, value, path, out);
                            }
                        } else {
                            self.check(rule, value, path, out);
                        }
                    }
                }
                // Requis sur un bloc `then` sans `properties` propres.
                if node["properties"].is_null()
                    && let Some(reqs) = node["required"].as_array()
                {
                    for key in reqs.iter().filter_map(Value::as_str) {
                        if !map.contains_key(key) {
                            out.push(format!("{}: Required", join(path, key)));
                        }
                    }
                }
                // Dictionnaires (`z.record`) : chaque valeur suit le schéma déclaré.
                if node["additionalProperties"].is_object() {
                    for (key, v) in map {
                        self.check(&node["additionalProperties"], v, &join(path, key), out);
                    }
                }
            }
            _ => {}
        }
    }
}

fn matches_pattern(pat: &str, value: &str) -> bool {
    let mut cache = REGEX_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let re = cache.entry(pat.to_string()).or_insert_with(|| {
        Regex::new(pat).unwrap_or_else(|_| Regex::new("$^").expect("regex fallback valide"))
    });
    re.is_match(value)
}

fn props(node: &Value) -> impl Iterator<Item = (&String, &Value)> {
    node["properties"].as_object().into_iter().flat_map(Map::iter)
}

fn join(path: &str, key: &str) -> String {
    if path.is_empty() { key.to_string() } else { format!("{path}.{key}") }
}

fn plain(v: &Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_string)
}

fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

impl Schema for ContractSchema {
    fn json(&self) -> Value {
        self.0.clone()
    }
    fn validate(&self, _: &mut Path, value: &Value, issues: &mut Issues) {
        let mut out = Vec::new();
        self.check(&self.0, value, "", &mut out);
        out.into_iter().for_each(|m| issues.push(m));
    }
    fn has_defaults(&self) -> bool {
        true
    }
    fn apply_defaults(&self, value: &mut Value) {
        self.fill(&self.0, value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tool(name: &str) -> ContractSchema {
        let t = crate::server::contract().into_iter().find(|t| t["name"] == name).unwrap();
        ContractSchema::new(t["inputSchema"].clone())
    }
    fn errors(s: &ContractSchema, v: &Value) -> Vec<String> {
        let mut out = vec![];
        s.check(&s.0, v, "", &mut out);
        out
    }

    #[test]
    fn messages_identiques_a_node() {
        assert_eq!(
            errors(&tool("discord_buttons"), &json!({"action": "bad"})),
            ["action: Invalid enum value. Expected 'creer' | 'enregistrer', received 'bad'"]
        );
        assert_eq!(
            errors(&tool("discord_manage_message"), &json!({"action": "modifier"})),
            ["channelId: Required", "messageId: Required", "newContent: Required"]
        );
        assert_eq!(
            errors(&tool("discord_read_messages"), &json!({"limit": 500})),
            ["limit: Number must be less than or equal to 100"]
        );
    }

    #[test]
    fn validation_punitive_cles_inconnues_et_snowflakes() {
        let err = errors(&tool("discord_servers"), &json!({"action": "info", "typo": 123}));
        assert!(err.iter().any(|e| e.contains("Unrecognized key(s) in object: 'typo'")), "{err:?}");

        let bad_id = errors(&tool("discord_read_messages"), &json!({"channelId": "not-a-snowflake"}));
        assert!(bad_id.iter().any(|e| e.contains("channelId: Invalid format")), "{bad_id:?}");

        let empty_bulk = errors(
            &tool("discord_manage_message"),
            &json!({"action": "supprimer_masse", "channelId": "1423718228861124699", "messageIds": ["1423718228861124699"]}),
        );
        assert!(empty_bulk.iter().any(|e| e.contains("at least 2 element(s)")), "{empty_bulk:?}");
    }

    #[test]
    fn defauts_injectes_meme_imbriques() {
        let mut v = json!({"action": "creer", "options": [{"label": "a", "value": "b"}]});
        tool("discord_menus").apply_defaults(&mut v);
        assert_eq!(v["minValues"], 1);
        assert_eq!(v["options"][0]["default"], false);
    }
}
