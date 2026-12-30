//! Feature "themes": `milkflint.themes`, the theme every device shows and
//! the custom themes made on the Themes page.
//!
//! The custom themes (`ui/src/theme/custom.ts`) are kept in one small JSON
//! file an upgrade and a backup keep. Replaces `features/themes/rpcd.uc`.
//!
//! `set` replaces the whole file and refuses anything but the shapes the
//! page writes: theme ids, names without control characters, colours as
//! `#rrggbb`, so nothing odd is stored or reaches a page's CSS. The file is
//! written as the plugin wrote it (ucode's `%J`, [`milkflint_core::ucjson`]).
//!
//! Strings containing embedded NUL bytes are rejected rather than truncated
//! before validation so nothing past a NUL can reach a page's CSS.

use std::sync::Arc;

use milkflint_core::uc::trim;
use milkflint_core::ucjson;
use milkflint_sys::Root;
use milkflint_ubus::{ArgType, Call, HandlerError, NO_ARGS, Object, Policy};
use serde::Deserialize;
use serde_json::{Map, Value, json};

/// The folder.
pub const DIR: &str = "/etc/milkflint";
/// The file.
pub const FILE: &str = "/etc/milkflint/themes.json";
const MAX_CUSTOM: usize = 24;
const MAX_TOKENS: usize = 80;
const MAX_BYTES: usize = 65_536;

/// `set`'s arguments: `{ theme: '', custom: [] }`.
pub const SET: &Policy = &[("theme", ArgType::String), ("custom", ArgType::Array)];

/// `set`'s arguments.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SetArgs {
    /// The theme every device shows (`''` or none: the default).
    pub theme: Option<String>,
    /// The custom themes.
    pub custom: Option<Value>,
}

fn all(s: &str, ok: impl Fn(u8) -> bool) -> bool {
    s.bytes().all(ok)
}

const fn lower_digit_dash(b: u8) -> bool {
    b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'
}

/// `/^[a-z][a-z0-9-]{0,47}$/` (no embedded NULs).
pub fn theme_id(v: Option<&Value>) -> bool {
    let Some(s) = v.and_then(Value::as_str) else {
        return false;
    };
    let b = s.as_bytes();
    (1..=48).contains(&b.len())
        && b.first().is_some_and(u8::is_ascii_lowercase)
        && all(s, lower_digit_dash)
}

/// `/^custom-[a-z0-9-]{1,40}$/` (no embedded NULs).
pub fn custom_id(v: Option<&Value>) -> bool {
    v.and_then(Value::as_str)
        .and_then(|s| s.strip_prefix("custom-"))
        .is_some_and(|rest| (1..=40).contains(&rest.len()) && all(rest, lower_digit_dash))
}

/// Up to 40 characters in the page (160 bytes), not blank, and no control
/// character (`[[:cntrl:]]` in the C locale: bytes below 0x20 and 0x7f) or
/// NUL.
pub fn name_ok(v: Option<&Value>) -> bool {
    v.and_then(Value::as_str).is_some_and(|s| {
        !trim(s).is_empty() && s.len() <= 160 && !s.bytes().any(|b| b < 0x20 || b == 0x7f)
    })
}

/// One scheme's colours: role names to `#rrggbb` (lower-cased); `None`
/// when anything else is there. None at all is `{}`.
pub fn scheme_colors(v: Option<&Value>) -> Option<Map<String, Value>> {
    let Some(v) = v.filter(|v| !v.is_null()) else {
        return Some(Map::new());
    };
    let obj = v.as_object().filter(|o| o.len() <= MAX_TOKENS)?;
    let mut out = Map::new();
    for (k, c) in obj {
        let key_ok = (1..=32).contains(&k.len()) && all(k, lower_digit_dash);
        let colour = c.as_str().filter(|c| {
            c.len() == 7
                && c.starts_with('#')
                && all(c.get(1..).unwrap_or_default(), |b| b.is_ascii_hexdigit())
        });
        let (true, Some(hex)) = (key_ok, colour) else {
            return None;
        };
        let _: Option<Value> = out.insert(k.clone(), Value::String(hex.to_ascii_lowercase()));
    }
    Some(out)
}

/// The plugin's `clean_custom()`: the list as it is stored, `None` when
/// any entry isn't one the page makes.
pub fn clean_custom(list: &Value) -> Option<Vec<Value>> {
    let list = list.as_array().filter(|l| l.len() <= MAX_CUSTOM)?;
    let mut out = Vec::with_capacity(list.len());
    let mut seen = std::collections::HashSet::new();
    for c in list {
        let c = c.as_object()?;
        let (id, name, base) = (c.get("id"), c.get("name"), c.get("base"));
        let id_text = id.and_then(Value::as_str).unwrap_or_default();
        if !custom_id(id) || seen.contains(id_text) || !name_ok(name) || !theme_id(base) {
            return None;
        }
        let colors = c.get("colors").filter(|v| !v.is_null());
        if colors.is_some_and(|v| !v.is_object()) {
            return None;
        }
        let light = scheme_colors(colors.and_then(|v| v.get("light")))?;
        let dark = scheme_colors(colors.and_then(|v| v.get("dark")))?;
        let _: bool = seen.insert(id_text.to_owned());
        out.push(json!({
            "id": id_text,
            "name": trim(name.and_then(Value::as_str).unwrap_or_default()),
            "base": base.cloned().unwrap_or(Value::Null),
            "colors": { "light": light, "dark": dark },
        }));
    }
    Some(out)
}

/// The stored file as `get` gives it: the theme when it's an id, and the
/// custom list as stored.
pub fn stored(text: Option<&str>) -> Value {
    let data: Value = text
        .and_then(|t| serde_json::from_str(t).ok())
        .unwrap_or(Value::Null);
    let theme = data.get("theme").filter(|t| theme_id(Some(t))).cloned();
    let custom = data
        .get("custom")
        .filter(|c| c.is_array() && data.is_object())
        .cloned()
        .unwrap_or_else(|| json!([]));
    json!({ "theme": theme, "custom": custom })
}

/// The file's text for `set`'s arguments, or the error `set` answers.
///
/// # Errors
/// `theme`, `custom` or `size`, as the plugin answered.
pub fn file_text(args: &SetArgs) -> Result<String, &'static str> {
    let theme = args.theme.as_deref().filter(|t| !t.is_empty());
    if theme.is_some_and(|t| !theme_id(Some(&Value::String(t.to_owned())))) {
        return Err("theme");
    }
    let custom = clean_custom(args.custom.as_ref().unwrap_or(&json!([]))).ok_or("custom")?;
    let text = ucjson::to_string(&json!({ "theme": theme, "custom": custom }));
    if text.len() > MAX_BYTES {
        return Err("size");
    }
    Ok(text)
}

fn set(root: &Root, args: &SetArgs) -> Value {
    let text = match file_text(args) {
        Ok(t) => t,
        Err(e) => return json!({ "error": e }),
    };
    // one level, as the plugin's mkdir(); there already is fine
    std::fs::create_dir(root.path(DIR)).unwrap_or(());
    match root.write_atomic(FILE, text.as_bytes(), 0o644) {
        Ok(()) => json!({ "saved": true }),
        Err(_) => json!({ "error": "write" }),
    }
}

/// `milkflint.themes`.
pub fn objects_with(root: Root) -> Vec<Object> {
    let root = Arc::new(root);
    vec![
        Object::new("milkflint.themes")
            .method_on(&root, "get", NO_ARGS, |root, _: Call, (): ()| async move {
                let text = root.read(FILE).ok().flatten();
                Ok::<_, HandlerError>(stored(text.as_deref()))
            })
            .method_on(&root, "set", SET, |root, _: Call, a: SetArgs| async move {
                Ok::<_, HandlerError>(set(&root, &a))
            }),
    ]
}

/// The feature's objects, on the router.
pub fn objects() -> Vec<Object> {
    objects_with(Root::system())
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    reason = "tests"
)]
mod tests {
    use milkflint_ubus::testing::Served;

    use super::*;

    fn s(v: &str) -> Value {
        Value::String(v.to_owned())
    }

    #[test]
    fn ids_and_names() {
        assert!(theme_id(Some(&s("honey-milk"))));
        assert!(theme_id(Some(&s(&"a".repeat(48)))));
        assert!(!theme_id(Some(&s(&"a".repeat(49)))));
        for bad in ["", "1abc", "Honey", "a_b", "a b", "a\n"] {
            assert!(!theme_id(Some(&s(bad))), "{bad:?}");
        }
        assert!(
            !theme_id(Some(&s("abc\0X Y"))),
            "embedded NULs must not bypass validation"
        );
        assert!(!theme_id(Some(&json!(5))));
        assert!(custom_id(Some(&s("custom-1"))));
        assert!(!custom_id(Some(&s("custom-"))));
        assert!(!custom_id(Some(&s(&format!("custom-{}", "a".repeat(41))))));
        assert!(name_ok(Some(&s("  Café au lait  "))));
        for bad in ["   ", "a\tb", "a\u{7f}", "a\0b", &"é".repeat(81)] {
            assert!(!name_ok(Some(&s(bad))), "{bad:?}");
        }
    }

    #[test]
    fn colours() {
        let c = scheme_colors(Some(&json!({"primary": "#AABBCC", "bg-2": "#000000"}))).unwrap();
        assert_eq!(
            Value::Object(c),
            json!({"primary": "#aabbcc", "bg-2": "#000000"})
        );
        assert_eq!(scheme_colors(None), Some(Map::new()));
        assert_eq!(scheme_colors(Some(&Value::Null)), Some(Map::new()));
        for bad in [
            json!({"Primary": "#aabbcc"}),
            json!({"p": "#abc"}),
            json!({"p": "red"}),
            json!([1]),
            json!("x"),
        ] {
            assert_eq!(scheme_colors(Some(&bad)), None, "{bad}");
        }
        let many: Map<String, Value> = (0..81).map(|i| (format!("k{i}"), s("#000000"))).collect();
        assert_eq!(scheme_colors(Some(&Value::Object(many))), None);
    }

    #[test]
    fn the_file() {
        let theme = |t: &str, custom: Value| SetArgs {
            theme: Some(t.to_owned()),
            custom: Some(custom),
        };
        assert_eq!(
            file_text(&theme("", json!([]))).unwrap(),
            r#"{ "theme": null, "custom": [ ] }"#
        );
        let one = json!([{ "id": "custom-a", "name": " Mine ", "base": "moss", "extra": 1,
                           "colors": { "light": { "primary": "#ABCDEF" } } }]);
        assert_eq!(
            file_text(&theme("moss", one)).unwrap(),
            r##"{ "theme": "moss", "custom": [ { "id": "custom-a", "name": "Mine", "base": "moss", "colors": { "light": { "primary": "#abcdef" }, "dark": { } } } ] }"##
        );
        assert_eq!(file_text(&theme("Bad", json!([]))), Err("theme"));
        let twice = json!([{ "id": "custom-a", "name": "x", "base": "moss" }, { "id": "custom-a", "name": "y", "base": "moss" }]);
        assert_eq!(file_text(&theme("", twice)), Err("custom"));
        assert_eq!(
            file_text(&theme(
                "",
                json!([{ "id": "custom-a", "name": "x", "base": "moss", "colors": 5 }])
            )),
            Err("custom")
        );
        let too_many: Vec<Value> = (0..25)
            .map(|i| json!({ "id": format!("custom-{i}"), "name": "x", "base": "moss" }))
            .collect();
        assert_eq!(file_text(&theme("", Value::Array(too_many))), Err("custom"));
        // each within its limits, too much together
        let colors: Map<String, Value> = (0..80)
            .map(|i| (format!("a-long-role-name-{i}"), s("#abcdef")))
            .collect();
        let large: Vec<Value> = (0..24)
            .map(|i| {
                json!({ "id": format!("custom-{i}"), "name": "x", "base": "moss",
                        "colors": { "light": colors, "dark": colors } })
            })
            .collect();
        assert_eq!(file_text(&theme("", Value::Array(large))), Err("size"));
        assert_eq!(
            file_text(&SetArgs::default()).unwrap(),
            r#"{ "theme": null, "custom": [ ] }"#
        );
    }

    #[test]
    fn reading_back() {
        assert_eq!(stored(None), json!({"theme": null, "custom": []}));
        assert_eq!(
            stored(Some("not json")),
            json!({"theme": null, "custom": []})
        );
        assert_eq!(stored(Some("[1]")), json!({"theme": null, "custom": []}));
        assert_eq!(
            stored(Some(r#"{"theme": "BAD", "custom": [{"anything": true}]}"#)),
            json!({"theme": null, "custom": [{"anything": true}]})
        );
        assert_eq!(
            stored(Some(r#"{"theme": "moss", "custom": {}}"#)),
            json!({"theme": "moss", "custom": []})
        );
    }

    #[test]
    fn set_writes_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        std::fs::create_dir_all(root.path("/etc")).unwrap();
        let a = SetArgs {
            theme: Some("moss".to_owned()),
            custom: None,
        };
        assert_eq!(set(&root, &a), json!({"saved": true}));
        assert_eq!(
            root.read(FILE).unwrap().unwrap(),
            r#"{ "theme": "moss", "custom": [ ] }"#
        );
        let missing = Root::at(dir.path().join("nowhere"));
        assert_eq!(set(&missing, &a), json!({"error": "write"}));
    }

    #[tokio::test]
    async fn what_a_device_sets_every_device_gets() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        root.mkdir_all("/etc");
        let served = Served::new(objects_with(root)).await.unwrap();
        let get = || served.call("milkflint.themes", "get", json!({}));
        assert_eq!(get().await, Ok(json!({ "theme": null, "custom": [] })));
        let set = |args| served.call("milkflint.themes", "set", args);
        assert_eq!(
            set(json!({ "theme": "moss" })).await,
            Ok(json!({ "saved": true }))
        );
        assert_eq!(
            set(json!({ "theme": "No Such" })).await,
            Ok(json!({ "error": "theme" }))
        );
        assert_eq!(get().await, Ok(json!({ "theme": "moss", "custom": [] })));
        assert_eq!(objects().len(), 1);
    }
}
