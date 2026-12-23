//! The fonts of a file that does not bring its own.
//!
//! Many Korean files name a font and leave it out, since every PC of their time had one like it.

use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_interpret::font::{FallbackFontQuery, FontData, FontQuery};
use hayro::hayro_interpret::hayro_cmap::CidFamily;
use resvg::usvg::fontdb::{Family, ID, Query, Stretch, Style, Weight};

use crate::drawing::FONTS;

/// The fonts of the systems for a script, the best first: those with serifs, and those without.
struct Script {
    serif: &'static [&'static str],
    plain: &'static [&'static str],
}

const KOREAN: Script = Script {
    serif: &[
        "Batang",
        "AppleMyungjo",
        "Noto Serif CJK KR",
        "Noto Serif KR",
        "NanumMyeongjo",
        "UnBatang",
    ],
    plain: &[
        "Malgun Gothic",
        "Apple SD Gothic Neo",
        "Noto Sans CJK KR",
        "Noto Sans KR",
        "NanumGothic",
        "UnDotum",
    ],
};
const JAPANESE: Script = Script {
    serif: &[
        "Yu Mincho",
        "MS Mincho",
        "Hiragino Mincho ProN",
        "Noto Serif CJK JP",
    ],
    plain: &[
        "Yu Gothic",
        "MS Gothic",
        "Hiragino Sans",
        "Noto Sans CJK JP",
    ],
};
const SIMPLIFIED: Script = Script {
    serif: &["SimSun", "Songti SC", "Noto Serif CJK SC"],
    plain: &["Microsoft YaHei", "PingFang SC", "Noto Sans CJK SC"],
};
const TRADITIONAL: Script = Script {
    serif: &["MingLiU", "PMingLiU", "Songti TC", "Noto Serif CJK TC"],
    plain: &["Microsoft JhengHei", "PingFang TC", "Noto Sans CJK TC"],
};
/// Has the characters of every script, and is better than none.
const LAST: [&str; 3] = ["Noto Sans CJK KR", "Arial Unicode MS", "WenQuanYi Zen Hei"];

/// How pages are read: with the fonts of the system for what the file leaves out.
pub fn settings() -> InterpreterSettings {
    InterpreterSettings {
        font_resolver: Arc::new(|wanted| match wanted {
            // The 14 that every reader brings.
            FontQuery::Standard(font) => Some(font.get_font_data()),
            FontQuery::Fallback(wanted) => {
                of_the_system(wanted).or_else(|| Some(wanted.pick_standard_font().get_font_data()))
            }
        }),
        ..InterpreterSettings::default()
    }
}

fn of_the_system(wanted: &FallbackFontQuery) -> Option<(FontData, u32)> {
    let script = match wanted.character_collection.as_ref()?.family {
        CidFamily::AdobeKorea1 => KOREAN,
        CidFamily::AdobeJapan1 => JAPANESE,
        CidFamily::AdobeGB1 => SIMPLIFIED,
        CidFamily::AdobeCNS1 => TRADITIONAL,
        _ => return None,
    };
    let named = [
        &wanted.font_family,
        &wanted.font_name,
        &wanted.post_script_name,
    ];
    let named = named.into_iter().flatten().map(String::as_str);
    let (first, then) = if wanted.is_serif {
        (script.serif, script.plain)
    } else {
        (script.plain, script.serif)
    };
    let known = first.iter().chain(then).chain(&LAST).copied();
    let bold = wanted.is_bold || wanted.font_weight >= 600;
    // One by one: a query for several takes the nearest of the first family it has.
    let found = named.chain(known).find_map(|family| {
        FONTS.query(&Query {
            families: &[Family::Name(family)],
            weight: if bold { Weight::BOLD } else { Weight::NORMAL },
            stretch: Stretch::Normal,
            style: Style::Normal,
        })
    })?;
    data_of(found)
}

/// The last font that was read. A file mostly leaves out the same one all along, and a font of
/// every Korean syllable has some 15 MB.
static LAST_READ: LazyLock<Mutex<Option<(ID, FontData, u32)>>> = LazyLock::new(Mutex::default);

fn data_of(id: ID) -> Option<(FontData, u32)> {
    let mut last = LAST_READ.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((kept, data, index)) = &*last
        && *kept == id
    {
        return Some((Arc::clone(data), *index));
    }
    let (bytes, index) = FONTS.with_face_data(id, |bytes, index| (bytes.to_vec(), index))?;
    let data: FontData = Arc::new(bytes);
    *last = Some((id, Arc::clone(&data), index));
    Some((data, index))
}
