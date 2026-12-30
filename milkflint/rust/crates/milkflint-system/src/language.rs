//! The language all devices use, or "auto" for each browser's own.
//! LuCI takes the first matching language pack installed on the router.

use std::sync::Arc;

use milkflint_sys::uci::Cursor;
use milkflint_sys::{Host, Runner};
use milkflint_ubus::{ArgType, Call, NO_ARGS, Object, Policy};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

const SET: &Policy = &[("language", ArgType::String), ("luci", ArgType::Array)];

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
struct Settings {
    language: String,
    #[serde(default)]
    luci: Vec<String>,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
struct Luci {
    lang: String,
    languages: Vec<String>,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
struct State {
    language: String,
    luci: Luci,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
enum Reply {
    Saved { saved: bool, luci: String },
    Failed { error: &'static str },
}

fn language_code(s: &str) -> bool {
    (2..=3).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_lowercase())
}

// The BCP 47 subset used in ui/src/i18n/locales.ts: language, optional
// script and optional region (de, zh-Hans, pt-BR, es-419).
fn valid_setting(s: &str) -> bool {
    if s == "auto" {
        return true;
    }
    let mut parts = s.split('-').peekable();
    if !parts.next().is_some_and(language_code) {
        return false;
    }
    let _script = parts.next_if(|part| {
        matches!(
            part.as_bytes(),
            [b'A'..=b'Z', b'a'..=b'z', b'a'..=b'z', b'a'..=b'z']
        )
    });
    parts.next().is_none_or(|part| {
        (part.len() == 2 && part.bytes().all(|b| b.is_ascii_uppercase()))
            || (part.len() == 3 && part.bytes().all(|b| b.is_ascii_digit()))
    }) && parts.next().is_none()
}

fn valid_luci(s: &str) -> bool {
    let Some((language, region)) = s.split_once('_') else {
        return language_code(s);
    };
    language_code(language)
        && (2..=4).contains(&region.len())
        && region
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

fn read(c: &mut Cursor) -> State {
    let language = c
        .package("milkflint")
        .and_then(|p| p.get_str("ui", "language"))
        .filter(|s| valid_setting(s))
        .unwrap_or("auto")
        .to_owned();
    let luci = c.package("luci");
    let mut languages: Vec<String> = luci
        .and_then(|p| p.section("languages"))
        .into_iter()
        .flat_map(|s| &s.options)
        .map(|(key, _)| key.clone())
        .collect();
    languages.sort_unstable();
    let lang = luci
        .and_then(|p| p.get_str("main", "lang"))
        .unwrap_or("auto")
        .to_owned();
    State {
        language,
        luci: Luci { lang, languages },
    }
}

fn prepare(c: &mut Cursor, a: &Settings) -> Result<String, &'static str> {
    if !valid_setting(&a.language) {
        return Err("language");
    }
    if a.luci.len() > 4 || !a.luci.iter().all(|code| valid_luci(code)) {
        return Err("luci");
    }
    let state = read(c);
    // English is built into LuCI, no pack needed.
    let lang = a
        .luci
        .iter()
        .find(|code| a.language != "auto" && (*code == "en" || state.luci.languages.contains(code)))
        .map_or("auto", String::as_str);
    let ours = state.language == a.language
        || ((c.section_type("milkflint", "ui").is_some() || c.set_type("milkflint", "ui", "ui"))
            && c.set("milkflint", "ui", "language", &a.language));
    let luci = state.luci.lang == lang || c.set("luci", "main", "lang", lang);
    (ours && luci).then(|| lang.to_owned()).ok_or("write")
}

async fn save<R: Runner>(host: &Host<R>, a: &Settings) -> Reply {
    let mut c = Cursor::new(host.root.clone());
    let luci = match prepare(&mut c, a) {
        Ok(lang) => lang,
        Err(error) => return Reply::Failed { error },
    };
    // Commit just the packages touched by prepare, in one batch.
    match c.commit(&[], &*host.runner).await {
        Ok(()) => Reply::Saved { saved: true, luci },
        Err(_) => Reply::Failed { error: "write" },
    }
}

/// `milkflint.language`, on `host`.
pub fn objects_with<R: Runner + 'static>(host: Host<R>) -> Vec<Object> {
    // reads and saves together, so simultaneous choices can't leave LuCI
    // following a different device's last save
    let gate = Arc::new(Mutex::new(host));
    vec![
        Object::new("milkflint.language")
            .method_on(&gate, "get", NO_ARGS, |gate, _: Call, (): ()| async move {
                let router = gate.lock().await;
                Ok(read(&mut Cursor::new(router.root.clone())))
            })
            .method_on(&gate, "set", SET, |gate, _: Call, a: Settings| async move {
                Ok(save(&*gate.lock().await, &a).await)
            }),
    ]
}

/// The feature's objects, on the router.
pub fn objects() -> Vec<Object> {
    objects_with(Host::system())
}

#[cfg(test)]
#[allow(clippy::panic_in_result_fn, reason = "tests with filesystem fixtures")]
mod tests {
    use std::{fs, io};

    use milkflint_sys::{FakeRunner, Output, Root, SystemClock};
    use milkflint_ubus::testing::Served;
    use serde_json::json;

    use super::*;

    fn settings(tag: &str, codes: &[&str]) -> Settings {
        Settings {
            language: tag.into(),
            luci: codes.iter().map(|&s| s.to_owned()).collect(),
        }
    }

    #[test]
    fn checks_settings_before_writing() {
        for tag in [
            "auto",
            "en",
            "de",
            "fr",
            "es",
            "pt-BR",
            "zh-Hans",
            "zh-Hans-CN",
            "es-419",
        ] {
            assert!(valid_setting(tag), "{tag}");
        }
        let mut c = Cursor::default();
        for tag in [
            "", "engb", "EN", "es-", "de-DE-x", "fr\n", "pt_br", "zh-HANS",
        ] {
            assert_eq!(prepare(&mut c, &settings(tag, &[])), Err("language"));
        }
        for codes in [
            &["de", "en", "fr", "es", "pt_br"][..],
            &["pt-BR"],
            &["zh_cn\n"],
            &[""],
        ] {
            assert_eq!(prepare(&mut c, &settings("es", codes)), Err("luci"));
        }
        assert_eq!(c.script(), "");
    }

    fn fixture() -> io::Result<(tempfile::TempDir, Root)> {
        let folder = tempfile::tempdir()?;
        let root = Root::at(folder.path());
        fs::create_dir_all(root.path("/etc/config"))?;
        fs::write(
            root.path("/etc/config/milkflint"),
            "config defaults 'defaults'\n",
        )?;
        fs::write(
            root.path("/etc/config/luci"),
            "config core 'main'\n option lang 'auto'\nconfig internal 'languages'\n option zh_cn 'Chinese'\n option pt_br 'Portuguese'\n",
        )?;
        Ok((folder, root))
    }

    #[test]
    fn keeps_choice_and_only_matches_installed_packs() -> io::Result<()> {
        let (_folder, root) = fixture()?;
        let mut c = Cursor::new(root);
        let initial = read(&mut c);
        assert_eq!(initial.language, "auto");
        assert_eq!(initial.luci.languages, ["pt_br", "zh_cn"]);
        for (tag, codes, expected) in [
            ("zh-Hans", &["zh", "zh_cn"][..], "zh_cn"),
            ("pt-BR", &["pt_br"], "pt_br"),
            ("de", &["de"], "auto"),
            ("en", &["en"], "en"),
            ("auto", &["en"], "auto"),
        ] {
            assert_eq!(
                prepare(&mut c, &settings(tag, codes)).as_deref(),
                Ok(expected)
            );
            let state = read(&mut c);
            assert_eq!(state.language, tag);
            assert_eq!(state.luci.lang, expected);
        }
        Ok(())
    }

    #[tokio::test]
    async fn commits_only_changes_and_reports_failure() -> io::Result<()> {
        let (_folder, root) = fixture()?;
        let mut c = Cursor::new(root.clone());
        let a = settings("de", &["de"]);
        assert_eq!(prepare(&mut c, &a).as_deref(), Ok("auto"));
        assert_eq!(
            c.script(),
            "set milkflint.ui=ui\nset milkflint.ui.language='de'\ncommit milkflint\n"
        );
        let runner = FakeRunner::new().answer("/sbin/uci batch", Output::ok(""));
        let host = Host::new(root, runner, SystemClock);
        assert!(matches!(save(&host, &a).await, Reply::Saved { .. }));
        assert!(matches!(
            save(&host, &a).await,
            Reply::Failed { error: "write" }
        ));
        Ok(())
    }

    #[test]
    fn a_settings_file_thats_missing_isnt_made_up() -> io::Result<()> {
        for missing in ["/etc/config/milkflint", "/etc/config/luci"] {
            let (_folder, root) = fixture()?;
            root.remove(missing);
            let mut c = Cursor::new(root);
            let chosen = prepare(&mut c, &settings("en", &["en"]));
            assert_eq!(chosen, Err("write"), "{missing}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn over_ubus() -> io::Result<()> {
        let (_folder, root) = fixture()?;
        let runner = FakeRunner::new().answer("/sbin/uci batch", Output::ok(""));
        let host = Host::new(root, runner.clone(), SystemClock);
        let served = Served::new(objects_with(host))
            .await
            .ok_or(io::ErrorKind::NotConnected)?;
        let get = served.call("milkflint.language", "get", json!({})).await;
        assert_eq!(
            get,
            Ok(json!({
                "language": "auto",
                "luci": { "lang": "auto", "languages": ["pt_br", "zh_cn"] },
            }))
        );
        let set = |args| served.call("milkflint.language", "set", args);
        let chinese = json!({ "language": "zh-Hans", "luci": ["zh", "zh_cn"] });
        assert_eq!(
            set(chinese).await,
            Ok(json!({ "saved": true, "luci": "zh_cn" }))
        );
        assert_eq!(
            set(json!({ "language": "../x" })).await,
            Ok(json!({ "error": "language" }))
        );
        assert_eq!(runner.seen().len(), 1);
        assert_eq!(objects().len(), 1);
        Ok(())
    }
}
