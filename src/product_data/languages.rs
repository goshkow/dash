//! Steam's interface, full audio and subtitle flags are independent.
use crate::install::language::LANGUAGES;
use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Language {
    pub name: String,
    pub interface: bool,
    pub audio: bool,
    pub subtitles: bool,
}

// StoreBrowse uses two separate enums. Preserve the gaps in both so a new
// or retired ID cannot shift a checkmark to a different language.
const STANDARD: [&str; 32] = [
    "english",
    "german",
    "french",
    "italian",
    "koreana",
    "spanish",
    "schinese",
    "tchinese",
    "russian",
    "thai",
    "japanese",
    "portuguese",
    "polish",
    "danish",
    "dutch",
    "finnish",
    "norwegian",
    "swedish",
    "hungarian",
    "czech",
    "romanian",
    "turkish",
    "brazilian",
    "bulgarian",
    "greek",
    "arabic",
    "ukrainian",
    "latam",
    "vietnamese",
    "",
    "indonesian",
    "malay",
];

const ADDITIONAL: [&str; 74] = [
    "Африкаанс",
    "Албанский",
    "Амхарский",
    "Армянский",
    "Ассамский",
    "Азербайджанский",
    "Бенгальский",
    "Баскский",
    "Белорусский",
    "Боснийский",
    "Каталанский",
    "Чероки",
    "Хорватский",
    "Дари",
    "Эстонский",
    "Филиппинский",
    "Галисийский",
    "Грузинский",
    "Гуджарати",
    "Панджаби (гурмукхи)",
    "Хауса",
    "Иврит",
    "Хинди",
    "Исландский",
    "Игбо",
    "",
    "Ирландский",
    "Каннада",
    "Казахский",
    "Кхмерский",
    "Киче",
    "Киньяруанда",
    "Конкани",
    "Киргизский",
    "Латышский",
    "Литовский",
    "Люксембургский",
    "Македонский",
    "",
    "Малаялам",
    "Мальтийский",
    "Маори",
    "Маратхи",
    "Монгольский",
    "Непальский",
    "Одия",
    "Персидский",
    "Кечуа",
    "Шотландский (скотс)",
    "Сербский",
    "Панджаби (шахмукхи)",
    "Синдхи",
    "Сингальский",
    "Словацкий",
    "Словенский",
    "Сорани",
    "Сесото",
    "Суахили",
    "Таджикский",
    "Тамильский",
    "Татарский",
    "Телугу",
    "Тигринья",
    "Тсвана",
    "Туркменский",
    "Урду",
    "Уйгурский",
    "Узбекский",
    "Валенсийский",
    "Валлийский",
    "Волоф",
    "Коса",
    "Йоруба",
    "Зулу",
];

fn name(row: &Value) -> Option<&'static str> {
    let id = row["elanguage"].as_i64()?;
    if id == -1 {
        let extra = usize::try_from(row["eadditionallanguage"].as_u64()?).ok()?;
        return ADDITIONAL.get(extra).copied().filter(|s| !s.is_empty());
    }
    let code = STANDARD.get(usize::try_from(id).ok()?)?;
    LANGUAGES
        .iter()
        .find(|(key, _)| key == code)
        .map(|&(_, name)| name)
}

fn prioritize(languages: &mut [Language]) {
    languages.sort_by_key(|row| match row.name.as_str() {
        "Русский" | "Russian" => 0,
        "Английский" | "English" => 1,
        _ => 2,
    });
}

pub fn parse(browse: &Value) -> Vec<Language> {
    let mut languages = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for row in super::rows(&browse["supported_languages"]) {
        let Some(name) = name(row) else { continue };
        let interface = row["supported"] == true;
        let audio = row["full_audio"] == true;
        let subtitles = row["subtitles"] == true;
        if (interface || audio || subtitles) && seen.insert(name) {
            languages.push(Language {
                name: name.into(),
                interface,
                audio,
                subtitles,
            });
        }
    }
    prioritize(&mut languages);
    languages
}

// appdetails has a list with voice markers, but no interface/subtitle flags.
pub(crate) fn fallback(names: &[String], audio: &[String]) -> Vec<Language> {
    let mut languages = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for s in names.iter().chain(audio) {
        let mut chars = s.trim().chars();
        let Some(first) = chars.next() else { continue };
        if seen.insert(s) {
            languages.push(Language {
                name: format!("{}{}", first.to_uppercase(), chars.as_str()),
                audio: audio.contains(s),
                ..Default::default()
            });
        }
    }
    prioritize(&mut languages);
    languages
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn independent_language_flags_and_both_steam_id_spaces() {
        let languages = parse(&json!({"supported_languages":[
            {"elanguage":-1,"eadditionallanguage":12,"supported":true},
            {"elanguage":0,"supported":true,"full_audio":true,"subtitles":false},
            {"elanguage":8,"supported":false,"full_audio":false,"subtitles":true},
            {"elanguage":0,"supported":true},
            {"elanguage":-1,"eadditionallanguage":38,"supported":true},
            {"elanguage":999,"supported":true},
            {"elanguage":1,"supported":"true"}
        ]}));
        assert_eq!(languages.len(), 3);
        assert_eq!(languages[0].name, "Русский");
        assert!(!languages[0].interface && !languages[0].audio && languages[0].subtitles);
        assert_eq!(languages[1].name, "Английский");
        assert!(languages[1].interface && languages[1].audio && !languages[1].subtitles);
        assert_eq!(languages[2].name, "Хорватский");
        assert_eq!(name(&json!({"elanguage":31})), Some("Малайский"));
        assert_eq!(
            name(&json!({"elanguage":-1,"eadditionallanguage":73})),
            Some("Зулу")
        );
    }

    #[test]
    fn fallback_only_marks_explicit_voice_support() {
        let languages = fallback(
            &["немецкий".into(), "русский".into()],
            &["английский".into()],
        );
        assert_eq!(languages.len(), 3);
        assert_eq!(languages[0].name, "Русский");
        assert_eq!(languages[1].name, "Английский");
        assert!(languages[1].audio && !languages[0].audio);
        assert!(languages.iter().all(|l| !l.interface && !l.subtitles));
    }
}
