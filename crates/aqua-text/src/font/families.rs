use unicode_script::Script;

const JAPANESE: &[&str] = &[
    "Yu Gothic UI",
    "Yu Gothic",
    "Meiryo UI",
    "Meiryo",
    "Hiragino Sans",
    "Hiragino Kaku Gothic ProN",
    "Noto Sans CJK JP",
    "Noto Sans JP",
    "Source Han Sans JP",
    "Noto Serif CJK JP",
    "Unifont-JP",
];

const SIMPLIFIED: &[&str] = &[
    "Microsoft YaHei UI",
    "Microsoft YaHei",
    "DengXian",
    "SimSun",
    "PingFang SC",
    "Noto Sans CJK SC",
    "Noto Sans SC",
    "Source Han Sans SC",
    "Noto Serif CJK SC",
    "WenQuanYi Zen Hei",
];

const TRADITIONAL: &[&str] = &[
    "Microsoft JhengHei UI",
    "Microsoft JhengHei",
    "PMingLiU",
    "PingFang TC",
    "Noto Sans CJK TC",
    "Noto Sans TC",
    "Source Han Sans TC",
    "Noto Serif CJK TC",
];

const HONG_KONG: &[&str] = &[
    "PingFang HK",
    "Noto Sans CJK HK",
    "Noto Sans HK",
    "Source Han Sans HC",
    "Noto Serif CJK HK",
    "Microsoft JhengHei UI",
    "PingFang TC",
    "Noto Sans CJK TC",
];

const KOREAN: &[&str] = &[
    "Malgun Gothic",
    "Apple SD Gothic Neo",
    "Gulim",
    "Noto Sans CJK KR",
    "Noto Sans KR",
    "Source Han Sans K",
    "Noto Serif CJK KR",
];

pub(super) fn han(locale: &str) -> &'static [&'static str] {
    let mut subtags = locale.split('-');
    let language = subtags.next();
    let mut traditional = false;
    let mut hong_kong = false;
    for part in subtags {
        if part.len() == 1 {
            break;
        }
        match part {
            "hans" => return SIMPLIFIED,
            "hant" | "tw" => traditional = true,
            "hk" | "mo" => hong_kong = true,
            _ => continue,
        }
    }
    match language {
        Some("ja") => JAPANESE,
        Some("ko") => KOREAN,
        Some("zh" | "yue") if hong_kong => HONG_KONG,
        Some("zh") if !traditional => SIMPLIFIED,
        Some("zh" | "yue") => TRADITIONAL,
        _ => &[],
    }
}

pub(super) fn for_script(script: Script) -> &'static [&'static str] {
    match script {
        Script::Hiragana | Script::Katakana => JAPANESE,
        Script::Hangul => KOREAN,
        Script::Bopomofo => TRADITIONAL,
        Script::Arabic => &[
            "Segoe UI",
            "Geeza Pro",
            "Noto Sans Arabic",
            "Noto Naskh Arabic",
        ],
        Script::Hebrew => &["Segoe UI", "Arial Hebrew", "Noto Sans Hebrew"],
        Script::Syriac => &["Estrangelo Edessa", "Noto Sans Syriac"],
        Script::Thaana => &["MV Boli", "Noto Sans Thaana"],
        Script::Devanagari => &[
            "Nirmala UI",
            "Mangal",
            "Kohinoor Devanagari",
            "Noto Sans Devanagari",
        ],
        Script::Bengali => &[
            "Nirmala UI",
            "Vrinda",
            "Kohinoor Bangla",
            "Noto Sans Bengali",
        ],
        Script::Gurmukhi => &["Nirmala UI", "Raavi", "Gurmukhi MN", "Noto Sans Gurmukhi"],
        Script::Gujarati => &[
            "Nirmala UI",
            "Shruti",
            "Gujarati Sangam MN",
            "Noto Sans Gujarati",
        ],
        Script::Oriya => &["Nirmala UI", "Kalinga", "Kohinoor Odia", "Noto Sans Oriya"],
        Script::Tamil => &["Nirmala UI", "Latha", "Tamil Sangam MN", "Noto Sans Tamil"],
        Script::Telugu => &[
            "Nirmala UI",
            "Gautami",
            "Kohinoor Telugu",
            "Noto Sans Telugu",
        ],
        Script::Kannada => &[
            "Nirmala UI",
            "Tunga",
            "Kannada Sangam MN",
            "Noto Sans Kannada",
        ],
        Script::Malayalam => &[
            "Nirmala UI",
            "Kartika",
            "Malayalam Sangam MN",
            "Noto Sans Malayalam",
        ],
        Script::Sinhala => &[
            "Nirmala UI",
            "Iskoola Pota",
            "Sinhala Sangam MN",
            "Noto Sans Sinhala",
        ],
        Script::Thai => &["Leelawadee UI", "Tahoma", "Thonburi", "Noto Sans Thai"],
        Script::Lao => &["Leelawadee UI", "Lao UI", "Lao Sangam MN", "Noto Sans Lao"],
        Script::Khmer => &[
            "Leelawadee UI",
            "Khmer UI",
            "Khmer Sangam MN",
            "Noto Sans Khmer",
        ],
        Script::Myanmar => &["Myanmar Text", "Myanmar Sangam MN", "Noto Sans Myanmar"],
        Script::Tibetan => &["Microsoft Himalaya", "Kailasa", "Noto Serif Tibetan"],
        Script::Mongolian => &["Mongolian Baiti", "Noto Sans Mongolian"],
        Script::Javanese => &["Javanese Text", "Noto Sans Javanese"],
        Script::Tai_Le => &["Microsoft Tai Le", "Noto Sans Tai Le"],
        Script::New_Tai_Lue => &["Microsoft New Tai Lue", "Noto Sans New Tai Lue"],
        Script::Phags_Pa => &["Microsoft PhagsPa", "Noto Sans PhagsPa"],
        Script::Yi => &["Microsoft Yi Baiti", "Noto Sans Yi"],
        Script::Ethiopic => &["Ebrima", "Nyala", "Kefa", "Noto Sans Ethiopic"],
        Script::Cherokee => &["Gadugi", "Plantagenet Cherokee", "Noto Sans Cherokee"],
        Script::Canadian_Aboriginal => &[
            "Gadugi",
            "Euphemia",
            "Euphemia UCAS",
            "Noto Sans Canadian Aboriginal",
        ],
        Script::Armenian => &["Segoe UI", "Sylfaen", "Mshtakan", "Noto Sans Armenian"],
        Script::Georgian => &["Segoe UI", "Sylfaen", "Noto Sans Georgian"],
        _ => &[],
    }
}
