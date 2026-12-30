//! Search engines' safe results and `YouTube`'s Restricted Mode, turned on
//! by asking for the name each service publishes for it in place of the
//! one the device asked.

use crate::{Profile, Restrict, Switch};

/// The name a service is asked for in place of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rewrite {
    /// Google Search with `SafeSearch`.
    Google,
    /// Bing with strict `SafeSearch`.
    Bing,
    /// `DuckDuckGo` with safe search.
    DuckDuckGo,
    /// Brave Search with safe search.
    Brave,
    /// `YouTube` in Restricted Mode.
    YouTube,
    /// `YouTube` in moderate Restricted Mode.
    YouTubeModerate,
}

impl Rewrite {
    /// The name to ask for, as it goes on the wire.
    pub const fn target(self) -> &'static [u8] {
        match self {
            Self::Google => b"\x0fforcesafesearch\x06google\x03com\x00",
            Self::Bing => b"\x06strict\x04bing\x03com\x00",
            Self::DuckDuckGo => b"\x04safe\x0aduckduckgo\x03com\x00",
            Self::Brave => b"\x09forcesafe\x06search\x05brave\x03com\x00",
            Self::YouTube => b"\x08restrict\x07youtube\x03com\x00",
            Self::YouTubeModerate => b"\x10restrictmoderate\x07youtube\x03com\x00",
        }
    }

    /// What `profile` asks for in place of `name`, a name as the rules are
    /// matched: lower case, with no dot at its end.
    pub(crate) fn of(name: &[u8], profile: &Profile) -> Option<Self> {
        if profile.safe_search == Switch::On {
            match name {
                b"www.bing.com" => return Some(Self::Bing),
                b"duckduckgo.com" | b"www.duckduckgo.com" | b"start.duckduckgo.com" => {
                    return Some(Self::DuckDuckGo);
                }
                b"search.brave.com" => return Some(Self::Brave),
                _ => {}
            }
            let bare = name.strip_prefix(b"www.").unwrap_or(name);
            if bare
                .strip_prefix(b"google.")
                .is_some_and(|domain| GOOGLE.binary_search(&domain).is_ok())
            {
                return Some(Self::Google);
            }
        }
        let youtube = match profile.youtube {
            Restrict::Off => return None,
            Restrict::Moderate => Self::YouTubeModerate,
            Restrict::Strict => Self::YouTube,
        };
        YOUTUBE.contains(&name).then_some(youtube)
    }
}

/// The names `YouTube`'s Restricted Mode is turned on for, as Google lists
/// them.
const YOUTUBE: [&[u8]; 5] = [
    b"www.youtube.com",
    b"m.youtube.com",
    b"youtubei.googleapis.com",
    b"youtube.googleapis.com",
    b"www.youtube-nocookie.com",
];

/// What follows `google.` in each domain Google Search answers on
/// (<https://www.google.com/supported_domains>), sorted.
const GOOGLE: &[&[u8]] = &[
    b"ad", b"ae", b"al", b"am", b"as", b"at", b"az", b"ba", b"be", b"bf", b"bg", b"bi", b"bj",
    b"bs", b"bt", b"by", b"ca", b"cat", b"cd", b"cf", b"cg", b"ch", b"ci", b"cl", b"cm", b"cn",
    b"co.ao", b"co.bw", b"co.ck", b"co.cr", b"co.id", b"co.il", b"co.in", b"co.jp", b"co.ke",
    b"co.kr", b"co.ls", b"co.ma", b"co.mz", b"co.nz", b"co.th", b"co.tz", b"co.ug", b"co.uk",
    b"co.uz", b"co.ve", b"co.vi", b"co.za", b"co.zm", b"co.zw", b"com", b"com.af", b"com.ag",
    b"com.ar", b"com.au", b"com.bd", b"com.bh", b"com.bn", b"com.bo", b"com.br", b"com.bz",
    b"com.co", b"com.cu", b"com.cy", b"com.do", b"com.ec", b"com.eg", b"com.et", b"com.fj",
    b"com.gh", b"com.gi", b"com.gt", b"com.hk", b"com.jm", b"com.kh", b"com.kw", b"com.lb",
    b"com.ly", b"com.mm", b"com.mt", b"com.mx", b"com.my", b"com.na", b"com.ng", b"com.ni",
    b"com.np", b"com.om", b"com.pa", b"com.pe", b"com.pg", b"com.ph", b"com.pk", b"com.pr",
    b"com.py", b"com.qa", b"com.sa", b"com.sb", b"com.sg", b"com.sl", b"com.sv", b"com.tj",
    b"com.tr", b"com.tw", b"com.ua", b"com.uy", b"com.vc", b"com.vn", b"cv", b"cz", b"de", b"dj",
    b"dk", b"dm", b"dz", b"ee", b"es", b"fi", b"fm", b"fr", b"ga", b"ge", b"gg", b"gl", b"gm",
    b"gr", b"gy", b"hn", b"hr", b"ht", b"hu", b"ie", b"im", b"iq", b"is", b"it", b"je", b"jo",
    b"kg", b"ki", b"kz", b"la", b"li", b"lk", b"lt", b"lu", b"lv", b"md", b"me", b"mg", b"mk",
    b"ml", b"mn", b"mu", b"mv", b"mw", b"ne", b"nl", b"no", b"nr", b"nu", b"pl", b"pn", b"ps",
    b"pt", b"ro", b"rs", b"ru", b"rw", b"sc", b"se", b"sh", b"si", b"sk", b"sm", b"sn", b"so",
    b"sr", b"st", b"td", b"tg", b"tl", b"tm", b"tn", b"to", b"tt", b"vu", b"ws",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(safe_search: Switch, youtube: Restrict) -> Profile {
        Profile {
            safe_search,
            youtube,
            ..Profile::EVERYONE
        }
    }

    fn of(name: &str, safe_search: Switch, youtube: Restrict) -> Option<Rewrite> {
        Rewrite::of(name.as_bytes(), &profile(safe_search, youtube))
    }

    #[test]
    fn the_google_domains_are_sorted_for_the_search() {
        assert!(GOOGLE.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn each_engine_has_its_name() {
        let cases = [
            ("google.com", Rewrite::Google),
            ("www.google.com", Rewrite::Google),
            ("www.google.co.uk", Rewrite::Google),
            ("google.de", Rewrite::Google),
            ("www.bing.com", Rewrite::Bing),
            ("duckduckgo.com", Rewrite::DuckDuckGo),
            ("www.duckduckgo.com", Rewrite::DuckDuckGo),
            ("start.duckduckgo.com", Rewrite::DuckDuckGo),
            ("search.brave.com", Rewrite::Brave),
        ];
        for (name, engine) in cases {
            assert_eq!(of(name, Switch::On, Restrict::Off), Some(engine), "{name}");
            assert_eq!(of(name, Switch::Off, Restrict::Strict), None, "{name}");
        }
    }

    #[test]
    fn other_names_of_theirs_are_left_alone() {
        for name in [
            "mail.google.com",
            "google.example",
            "www.google.com.example.org",
            "notgoogle.com",
            "bing.com",
            "brave.com",
            "forcesafesearch.google.com",
            "safe.duckduckgo.com",
        ] {
            assert_eq!(of(name, Switch::On, Restrict::Strict), None, "{name}");
        }
    }

    #[test]
    fn youtube_is_restricted_as_far_as_asked() {
        for name in YOUTUBE {
            let name = core::str::from_utf8(name).unwrap();
            assert_eq!(
                of(name, Switch::Off, Restrict::Strict),
                Some(Rewrite::YouTube)
            );
            assert_eq!(
                of(name, Switch::Off, Restrict::Moderate),
                Some(Rewrite::YouTubeModerate)
            );
            assert_eq!(of(name, Switch::On, Restrict::Off), None);
        }
        assert_eq!(of("i.ytimg.com", Switch::On, Restrict::Strict), None);
    }

    #[test]
    fn every_target_is_a_name_on_the_wire() {
        for rewrite in [
            Rewrite::Google,
            Rewrite::Bing,
            Rewrite::DuckDuckGo,
            Rewrite::Brave,
            Rewrite::YouTube,
            Rewrite::YouTubeModerate,
        ] {
            let mut rest = rewrite.target();
            while let Some((&len, after)) = rest.split_first() {
                if len == 0 {
                    assert!(after.is_empty(), "{rewrite:?}");
                    break;
                }
                assert!(len <= 63 && after.len() > usize::from(len), "{rewrite:?}");
                rest = &after[usize::from(len)..];
            }
            assert_eq!(rewrite.target().last(), Some(&0), "{rewrite:?}");
        }
    }
}
