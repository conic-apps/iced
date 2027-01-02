use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use cosmic_text::fontdb;
use cosmic_text::skrifa::{FontRef, MetadataProvider as _, Tag};
use unicode_script::Script;

use super::VariableWeight;

const WEIGHTS: [u16; 9] = [100, 200, 300, 400, 500, 600, 700, 800, 900];
const WGHT: Tag = Tag::new(b"wght");

const COMMON_BASE: &[&str] = &[
    "Noto Sans",
    "DejaVu Sans",
    "FreeSans",
    "Noto Sans Mono",
    "DejaVu Sans Mono",
    "FreeMono",
    "Noto Sans Symbols",
    "Noto Sans Symbols2",
    "Noto Color Emoji",
];

const HAN_SC: &[&str] = &[
    "Noto Sans CJK SC",
    "Source Han Sans SC",
    "Source Han Sans CN",
    "WenQuanYi Micro Hei",
    "WenQuanYi Zen Hei",
    "Sarasa Gothic SC",
    "Sarasa UI SC",
    "IBM Plex Sans SC",
    "HarmonyOS Sans SC",
    "MiSans",
    "Droid Sans Fallback",
    "Noto Sans CJK TC",
    "Noto Sans CJK JP",
    "AR PL UMing CN",
];

const HAN_TC: &[&str] = &[
    "Noto Sans CJK TC",
    "Source Han Sans TC",
    "Source Han Sans TW",
    "WenQuanYi Micro Hei",
    "WenQuanYi Zen Hei",
    "Sarasa Gothic TC",
    "Droid Sans Fallback",
    "Noto Sans CJK HK",
    "Noto Sans CJK SC",
    "Noto Sans CJK JP",
];

const HAN_HK: &[&str] = &[
    "Noto Sans CJK HK",
    "Source Han Sans HK",
    "Noto Sans CJK TC",
    "WenQuanYi Micro Hei",
    "WenQuanYi Zen Hei",
    "Droid Sans Fallback",
    "Noto Sans CJK SC",
];

const HAN_JP: &[&str] = &[
    "Noto Sans CJK JP",
    "Source Han Sans JP",
    "Source Han Sans",
    "IPAexGothic",
    "IPAPGothic",
    "VL Gothic",
    "TakaoPGothic",
    "Droid Sans Fallback",
    "Noto Sans CJK SC",
];

const HAN_KR: &[&str] = &[
    "Noto Sans CJK KR",
    "Source Han Sans K",
    "Source Han Sans KR",
    "NanumGothic",
    "UnDotum",
    "Droid Sans Fallback",
    "Noto Sans CJK SC",
];

const COMMON_SC: &[&str] = &[
    "Noto Sans",
    "DejaVu Sans",
    "FreeSans",
    "Noto Sans Mono",
    "DejaVu Sans Mono",
    "FreeMono",
    "Noto Sans Symbols",
    "Noto Sans Symbols2",
    "Noto Color Emoji",
    "Noto Sans CJK SC",
    "Source Han Sans SC",
    "Source Han Sans CN",
    "WenQuanYi Micro Hei",
    "WenQuanYi Zen Hei",
    "Sarasa Gothic SC",
    "Droid Sans Fallback",
];

const COMMON_TC: &[&str] = &[
    "Noto Sans",
    "DejaVu Sans",
    "FreeSans",
    "Noto Sans Mono",
    "DejaVu Sans Mono",
    "FreeMono",
    "Noto Sans Symbols",
    "Noto Sans Symbols2",
    "Noto Color Emoji",
    "Noto Sans CJK TC",
    "Source Han Sans TC",
    "Source Han Sans TW",
    "WenQuanYi Micro Hei",
    "WenQuanYi Zen Hei",
    "Droid Sans Fallback",
    "Noto Sans CJK SC",
];

const COMMON_HK: &[&str] = &[
    "Noto Sans",
    "DejaVu Sans",
    "FreeSans",
    "Noto Sans Mono",
    "DejaVu Sans Mono",
    "FreeMono",
    "Noto Sans Symbols",
    "Noto Sans Symbols2",
    "Noto Color Emoji",
    "Noto Sans CJK HK",
    "Source Han Sans HK",
    "Noto Sans CJK TC",
    "WenQuanYi Micro Hei",
    "Droid Sans Fallback",
    "Noto Sans CJK SC",
];

const COMMON_JP: &[&str] = &[
    "Noto Sans",
    "DejaVu Sans",
    "FreeSans",
    "Noto Sans Mono",
    "DejaVu Sans Mono",
    "FreeMono",
    "Noto Sans Symbols",
    "Noto Sans Symbols2",
    "Noto Color Emoji",
    "Noto Sans CJK JP",
    "Source Han Sans JP",
    "IPAexGothic",
    "Droid Sans Fallback",
    "Noto Sans CJK SC",
];

const COMMON_KR: &[&str] = &[
    "Noto Sans",
    "DejaVu Sans",
    "FreeSans",
    "Noto Sans Mono",
    "DejaVu Sans Mono",
    "FreeMono",
    "Noto Sans Symbols",
    "Noto Sans Symbols2",
    "Noto Color Emoji",
    "Noto Sans CJK KR",
    "Source Han Sans K",
    "NanumGothic",
    "Droid Sans Fallback",
    "Noto Sans CJK SC",
];

const YI_FALLBACK: &[&str] = &[
    "Noto Sans Yi",
    "Noto Sans CJK SC",
    "Source Han Sans SC",
    "WenQuanYi Micro Hei",
    "Droid Sans Fallback",
];

/// Unix font fallback policy for Linux and BSD systems.
///
/// Extends `cosmic-text`'s default Unix fallback list with common CJK font
/// families (such as Source Han Sans, WenQuanYi, Sarasa, and Droid Sans
/// Fallback) and appends locale-appropriate CJK families to `common_fallback`
/// so full-width punctuation (`Script::Common`) resolves directly instead of
/// scanning every face in `fontdb`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct UnixFallback {
    common: &'static [&'static str],
}

impl UnixFallback {
    pub(crate) fn new(locale: &str) -> Self {
        Self {
            common: common_for_locale(locale),
        }
    }
}

impl cosmic_text::Fallback for UnixFallback {
    fn common_fallback(&self) -> &'static [&'static str] {
        self.common
    }

    fn forbidden_fallback(&self) -> &'static [&'static str] {
        cosmic_text::PlatformFallback.forbidden_fallback()
    }

    fn script_fallback(
        &self,
        script: Script,
        locale: &str,
    ) -> &'static [&'static str] {
        match script {
            Script::Han | Script::Bopomofo => han_unification(locale),
            Script::Hiragana | Script::Katakana => HAN_JP,
            Script::Hangul => HAN_KR,
            Script::Yi => YI_FALLBACK,
            _ => cosmic_text::PlatformFallback.script_fallback(script, locale),
        }
    }
}

/// Registers missing CSS weight stops on system variable fonts and static Unix
/// fallback families, then rebuilds `raw` with [`UnixFallback`].
///
/// On Linux and FreeBSD, system variable fonts such as `NotoSansCJK-VF.ttc`
/// expose a single static `OS/2.usWeightClass` (often `100` / Thin) to
/// `fontdb`, while static CJK packages (e.g. `WenQuanYi Micro Hei` or
/// Regular+Bold Noto CJK) omit intermediate weights like `500`/`600`. Because
/// `cosmic-text`'s `FontFallbackIter` filters preset script and common
/// fallbacks by `font_weight_diff == 0`, any mismatched weight misses the
/// preset fallback and falls back to shaping every run against hundreds of
/// system fonts.
pub(crate) fn configure(
    raw: cosmic_text::FontSystem,
) -> (cosmic_text::FontSystem, Vec<VariableWeight>) {
    let (locale, mut db) = raw.into_locale_and_db();
    let variable_weights = register_system_variable_weights(&mut db);
    fill_static_fallback_weights(&mut db);

    let fallback = UnixFallback::new(&locale);
    let system = cosmic_text::FontSystem::new_with_locale_and_db_and_fallback(
        locale, db, fallback,
    );

    (system, variable_weights)
}

#[derive(Hash, PartialEq, Eq)]
enum SourceKey {
    File(PathBuf),
    Binary(usize),
}

type WeightKey = (String, fontdb::Style, fontdb::Stretch, u16);

fn existing_weight_keys(db: &fontdb::Database) -> HashSet<WeightKey> {
    let mut keys = HashSet::new();

    for face in db.faces() {
        for (family, _) in &face.families {
            let _ = keys.insert((
                family.to_ascii_lowercase(),
                face.style,
                face.stretch,
                face.weight.0,
            ));
        }
    }

    keys
}

fn register_system_variable_weights(
    db: &mut fontdb::Database,
) -> Vec<VariableWeight> {
    let mut by_source: HashMap<SourceKey, Vec<(fontdb::ID, u32)>> =
        HashMap::new();

    for face in db.faces() {
        let key = match &face.source {
            fontdb::Source::File(path)
            | fontdb::Source::SharedFile(path, _) => {
                SourceKey::File(path.clone())
            }
            fontdb::Source::Binary(data) => {
                SourceKey::Binary(data.as_ref().as_ref().as_ptr() as usize)
            }
        };
        by_source
            .entry(key)
            .or_default()
            .push((face.id, face.index));
    }

    let mut variable_faces: Vec<(fontdb::ID, f32, f32, f32)> = Vec::new();

    for entries in by_source.values() {
        let Some(&(first_id, _)) = entries.first() else {
            continue;
        };

        let _ = db.with_face_data(first_id, |data, _| {
            for &(id, index) in entries {
                let Ok(font_ref) = FontRef::from_index(data, index) else {
                    continue;
                };
                if let Some(wght) =
                    font_ref.axes().iter().find(|axis| axis.tag() == WGHT)
                {
                    variable_faces.push((
                        id,
                        wght.min_value(),
                        wght.max_value(),
                        wght.default_value(),
                    ));
                }
            }
        });
    }

    let mut existing = existing_weight_keys(db);
    let mut variable_weights = Vec::new();

    for (id, min, max, default_weight) in variable_faces {
        let Some(face) = db.face(id).cloned() else {
            continue;
        };

        let lower_families: Vec<String> = face
            .families
            .iter()
            .map(|(family, _)| family.to_ascii_lowercase())
            .collect();

        for (family, _) in &face.families {
            let already_tracked =
                variable_weights.iter().any(|entry: &VariableWeight| {
                    entry.style == face.style
                        && entry.stretch == face.stretch
                        && entry.family.eq_ignore_ascii_case(family)
                });

            if !already_tracked {
                variable_weights.push(VariableWeight {
                    family: family.clone(),
                    style: face.style,
                    stretch: face.stretch,
                    default_weight,
                });
            }
        }

        for weight in WEIGHTS {
            let value = f32::from(weight);

            if value < min || value > max || weight == face.weight.0 {
                continue;
            }

            let exists = lower_families.iter().any(|family| {
                existing.contains(&(
                    family.clone(),
                    face.style,
                    face.stretch,
                    weight,
                ))
            });

            if exists {
                continue;
            }

            let mut variant = face.clone();
            variant.weight = fontdb::Weight(weight);
            let _ = db.push_face_info(variant);

            for family in &lower_families {
                let _ = existing.insert((
                    family.clone(),
                    face.style,
                    face.stretch,
                    weight,
                ));
            }
        }
    }

    variable_weights
}

/// Synthesizes missing CSS weight entries for static Unix fallback families
/// (e.g. Regular-only or Regular+Bold CJK fonts) so `FontFallbackIter`'s
/// `font_weight_diff == 0` filter still matches them for weights like `500`
/// and `600`.
fn fill_static_fallback_weights(db: &mut fontdb::Database) {
    let mut existing = existing_weight_keys(db);
    let mut groups: HashMap<
        (String, fontdb::Style, fontdb::Stretch),
        Vec<fontdb::FaceInfo>,
    > = HashMap::new();

    for face in db.faces() {
        let mut seen_for_face = HashSet::new();
        for (name, _) in &face.families {
            if is_known_fallback_family(name) {
                let lower = name.to_ascii_lowercase();
                if seen_for_face.insert(lower.clone()) {
                    groups
                        .entry((lower, face.style, face.stretch))
                        .or_default()
                        .push(face.clone());
                }
            }
        }
    }

    for ((family, style, stretch), faces) in groups {
        for target in WEIGHTS {
            if existing.contains(&(family.clone(), style, stretch, target)) {
                continue;
            }

            let Some(closest) = closest_face_for_weight(&faces, target) else {
                continue;
            };

            let mut variant = closest.clone();
            variant.weight = fontdb::Weight(target);
            let _ = db.push_face_info(variant);

            for (name, _) in &closest.families {
                let _ = existing.insert((
                    name.to_ascii_lowercase(),
                    style,
                    stretch,
                    target,
                ));
            }
        }
    }
}

/// CSS Fonts Level 4 weight matching over the available faces in one
/// `(family, style, stretch)` group.
fn closest_face_for_weight(
    faces: &[fontdb::FaceInfo],
    target: u16,
) -> Option<&fontdb::FaceInfo> {
    let exact = |w: u16| faces.iter().find(|face| face.weight.0 == w);

    if let Some(face) = exact(target) {
        return Some(face);
    }

    let prefer_lower = |max_w: u16| {
        faces
            .iter()
            .filter(|face| face.weight.0 <= max_w)
            .max_by_key(|face| face.weight.0)
    };
    let prefer_higher = |min_w: u16| {
        faces
            .iter()
            .filter(|face| face.weight.0 >= min_w)
            .min_by_key(|face| face.weight.0)
    };

    if target == 400 {
        exact(500)
            .or_else(|| prefer_lower(400))
            .or_else(|| prefer_higher(500))
    } else if target == 500 {
        exact(400)
            .or_else(|| prefer_lower(400))
            .or_else(|| prefer_higher(500))
    } else if target < 400 {
        prefer_lower(target).or_else(|| prefer_higher(target))
    } else {
        prefer_higher(target).or_else(|| prefer_lower(target))
    }
}

fn is_known_fallback_family(name: &str) -> bool {
    let lists: [&[&str]; 7] = [
        COMMON_BASE,
        HAN_SC,
        HAN_TC,
        HAN_HK,
        HAN_JP,
        HAN_KR,
        YI_FALLBACK,
    ];

    lists
        .into_iter()
        .flatten()
        .any(|family| family.eq_ignore_ascii_case(name))
}

fn locale_bucket(locale: &str) -> LocaleBucket {
    let lower = locale.to_ascii_lowercase();
    let normalized = lower.replace('_', "-");

    if normalized == "ja" || normalized.starts_with("ja-") {
        LocaleBucket::Ja
    } else if normalized == "ko" || normalized.starts_with("ko-") {
        LocaleBucket::Ko
    } else if normalized.starts_with("zh-hk") || normalized.starts_with("zh-mo")
    {
        LocaleBucket::ZhHk
    } else if normalized.starts_with("zh-tw")
        || normalized.starts_with("zh-hant")
    {
        LocaleBucket::ZhTw
    } else {
        LocaleBucket::ZhSc
    }
}

#[derive(Clone, Copy)]
enum LocaleBucket {
    Ja,
    Ko,
    ZhHk,
    ZhTw,
    ZhSc,
}

fn han_unification(locale: &str) -> &'static [&'static str] {
    match locale_bucket(locale) {
        LocaleBucket::Ja => HAN_JP,
        LocaleBucket::Ko => HAN_KR,
        LocaleBucket::ZhHk => HAN_HK,
        LocaleBucket::ZhTw => HAN_TC,
        LocaleBucket::ZhSc => HAN_SC,
    }
}

fn common_for_locale(locale: &str) -> &'static [&'static str] {
    match locale_bucket(locale) {
        LocaleBucket::Ja => COMMON_JP,
        LocaleBucket::Ko => COMMON_KR,
        LocaleBucket::ZhHk => COMMON_HK,
        LocaleBucket::ZhTw => COMMON_TC,
        LocaleBucket::ZhSc => COMMON_SC,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        UnixFallback, closest_face_for_weight, fill_static_fallback_weights,
    };
    use cosmic_text::{Fallback as _, fontdb};
    use std::sync::Arc;
    use unicode_script::Script;

    fn dummy_face(family: &str, weight: u16) -> fontdb::FaceInfo {
        fontdb::FaceInfo {
            id: fontdb::ID::dummy(),
            source: fontdb::Source::Binary(Arc::new(&[][..])),
            index: 0,
            families: vec![(
                family.to_owned(),
                fontdb::Language::English_UnitedStates,
            )],
            post_script_name: family.to_owned(),
            style: fontdb::Style::Normal,
            weight: fontdb::Weight(weight),
            stretch: fontdb::Stretch::Normal,
            monospaced: false,
        }
    }

    #[test]
    fn closest_weight_follows_css_matching_for_static_regular_and_bold() {
        let faces = vec![
            dummy_face("Noto Sans CJK SC", 400),
            dummy_face("Noto Sans CJK SC", 700),
        ];

        assert_eq!(
            closest_face_for_weight(&faces, 300).map(|f| f.weight.0),
            Some(400)
        );
        assert_eq!(
            closest_face_for_weight(&faces, 500).map(|f| f.weight.0),
            Some(400)
        );
        assert_eq!(
            closest_face_for_weight(&faces, 600).map(|f| f.weight.0),
            Some(700)
        );
        assert_eq!(
            closest_face_for_weight(&faces, 800).map(|f| f.weight.0),
            Some(700)
        );
    }

    #[test]
    fn fill_static_fallback_weights_covers_all_css_weights() {
        let mut db = fontdb::Database::new();
        let _ = db.push_face_info(dummy_face("WenQuanYi Micro Hei", 400));

        fill_static_fallback_weights(&mut db);

        for weight in [100, 200, 300, 400, 500, 600, 700, 800, 900] {
            let found = db.faces().any(|face| {
                face.weight.0 == weight
                    && face
                        .families
                        .iter()
                        .any(|(name, _)| name == "WenQuanYi Micro Hei")
            });
            assert!(found, "missing synthesized weight {weight}");
        }
    }

    #[test]
    fn unix_fallback_routes_cjk_locales_and_includes_cjk_in_common_fallback() {
        let sc = UnixFallback::new("zh_CN");
        assert_eq!(
            sc.script_fallback(Script::Han, "zh_CN").first().copied(),
            Some("Noto Sans CJK SC")
        );
        assert!(sc.common_fallback().contains(&"Noto Sans CJK SC"));

        let tc = UnixFallback::new("zh-TW");
        assert_eq!(
            tc.script_fallback(Script::Han, "zh-TW").first().copied(),
            Some("Noto Sans CJK TC")
        );
        assert!(tc.common_fallback().contains(&"Noto Sans CJK TC"));

        let jp = UnixFallback::new("ja_JP");
        assert_eq!(
            jp.script_fallback(Script::Han, "ja_JP").first().copied(),
            Some("Noto Sans CJK JP")
        );
        assert!(jp.common_fallback().contains(&"Noto Sans CJK JP"));

        let kr = UnixFallback::new("ko-KR");
        assert_eq!(
            kr.script_fallback(Script::Han, "ko-KR").first().copied(),
            Some("Noto Sans CJK KR")
        );
        assert!(kr.common_fallback().contains(&"Noto Sans CJK KR"));
    }
}
