//! Stable Steam store language IDs and their localized display labels.

use std::collections::HashMap;
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

/// A language listed by Steam; `full_audio` says the store explicitly marked full audio.
/// The list alone cannot distinguish interface support from subtitles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SupportedLanguage {
    pub id: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub full_audio: bool,
}

/// The languages positively reported by Steam. If a provider label was
/// unrecognized, missing IDs cannot be treated as unsupported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SupportedLanguages {
    pub known: Vec<SupportedLanguage>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub incomplete: bool,
}

/// The English name of a stable Steam store language ID.
pub fn supported_language_name(id: &str) -> Option<&'static str> {
    supported_language_label(id, "english")
}

/// The language name for a Heroic/BCP 47 or Steam locale, falling back to English.
pub fn supported_language_label(id: &str, locale: &str) -> Option<&'static str> {
    let locale = if LOCALES.contains(&locale) { locale } else { crate::focus::steam_language(locale) };
    let index = LOCALES.iter().position(|l| *l == locale).unwrap_or(0);
    LANGUAGES.binary_search_by_key(&id, |(id, _)| *id).ok().map(|i| LANGUAGES[i].1[index])
}

/// Steam returns translated names in appdetails rather than IDs. Match only known names;
/// an unrecognized name is never inferred from the store's display language.
pub fn supported_language_id(label: &str) -> Option<&'static str> {
    // All keys already live in the static catalog. Borrow them, so parsing
    // provider data does not allocate a lowercase copy of every translated label.
    static BY_LABEL: LazyLock<HashMap<&'static str, &'static str>> = LazyLock::new(|| {
        LANGUAGES
            .iter()
            .flat_map(|(id, labels)| labels.iter().map(move |label| (*label, *id)))
            .chain(ENGLISH_ALIASES.iter().copied())
            .collect()
    });
    BY_LABEL.get(label.trim()).copied()
}

// Stable IDs and factual language names from Steam's store search supportedlang filter.
// Columns cover the locales accepted by focus::steam_language; English comes first.
// Labels are distinct even for different scripts and regional variants.
// See https://partner.steamgames.com/doc/store/localization/languages and
// https://store.steampowered.com/search/?l=english (data-value / data-loc).
#[rustfmt::skip]
const LOCALES: &[&str] = &["english", "portuguese", "brazilian", "spanish", "french", "german", "italian", "japanese", "koreana", "russian", "polish", "dutch", "swedish", "turkish", "ukrainian", "hungarian", "czech", "schinese", "tchinese"];

#[rustfmt::skip]
const LANGUAGES: &[(&str, [&str; LOCALES.len()])] = &[
    ("afrikaans", ["Afrikaans", "Afrikaans", "Africâner", "Afrikáans", "Afrikaans", "Afrikaans", "Afrikaans", "アフリカーンス語", "아프리칸스어", "африкаанс", "Afrikaans", "Afrikaans", "Afrikaans", "Afrikaanca (Güney Afrika dili)", "африкаанс", "Afrikaans", "Afrikánština", "南非语", "南非文"]),
    ("albanian", ["Albanian", "Albanês", "Albanês", "Albanés", "Albanais", "Albanisch", "Albanese", "アルバニア語", "알바니아어", "албанский", "Albański", "Albanees", "Albanska", "Arnavutça", "албанська", "Albán", "Albánština", "阿尔巴尼亚语", "阿爾巴尼亞文"]),
    ("amharic", ["Amharic", "Amárico", "Amárico", "Amárico", "Amharique", "Amharisch", "Amarico", "アムハラ語", "암하라어", "амхарский", "Amharski", "Amhaars", "Amhariska", "Amharca", "амхарська", "Amhara", "Amharština", "阿姆哈拉语", "安哈拉語"]),
    ("arabic", ["Arabic", "Árabe", "Árabe", "Árabe", "Arabe", "Arabisch", "Arabo", "アラビア語", "아랍어", "арабский", "Arabski", "Arabisch", "Arabiska", "Arapça", "арабська", "Arab", "Arabština", "阿拉伯语", "阿拉伯文"]),
    ("armenian", ["Armenian", "Arménio", "Armênio", "Armenio", "Arménien", "Armenisch", "Armeno", "アルメニア語", "아르메니아어", "армянский", "Ormiański", "Armeens", "Armeniska", "Ermenice", "вірменська", "Örmény", "Arménština", "亚美尼亚语", "亞美尼亞文"]),
    ("assamese", ["Assamese", "Assamês", "Assamês", "Asamés", "Assamais", "Assamesisch", "Assamese", "アッサム語", "아삼어", "ассамский", "Asamski", "Assamees", "Assamesiska", "Assam Dili", "ассамська", "Asszámi", "Ásámština", "阿萨姆语", "阿薩姆語"]),
    ("azerbaijani", ["Azerbaijani", "Azerbaijano", "Azeri", "Azerí", "Azéri", "Aserbaidschanisch", "Azerbaigiano", "アゼルバイジャン語", "아제르바이잔어", "азербайджанский", "Azerbejdżański", "Azerbeidzjaans", "Azerbajdzjanska", "Azerice", "азербайджанська", "Azerbajdzsáni", "Ázerbájdžánština", "阿塞拜疆语", "亞塞拜然文"]),
    ("bangla", ["Bangla", "Bangla", "Bengali", "Bengalí", "Bengali", "Bengali", "Bengalese", "ベンガル語", "뱅골어", "бенгальский", "Bengalski", "Bengaals", "Bengali", "Bangla", "бенгальська", "Bengáli", "Bengálština", "孟加拉语", "孟加拉文"]),
    ("basque", ["Basque", "Basco", "Basco", "Euskera", "Basque", "Baskisch", "Basco", "バスク語", "바스크어", "баскский", "Baskijski", "Baskisch", "Baskiska", "Baskça", "баскська", "Baszk", "Baskičtina", "巴斯克语", "巴斯克語"]),
    ("belarusian", ["Belarusian", "Bielorrusso", "Bielorrusso", "Bielorruso", "Biélorusse", "Belarussisch", "Bielorusso", "ベラルーシ語", "벨라루스어", "беларуский", "Białoruski", "Belarussisch", "Belarusiska", "Belarusça", "білоруська", "Belarusz", "Běloruština", "白俄罗斯语", "白俄羅斯語"]),
    ("bosnian", ["Bosnian", "Bósnio", "Bósnio", "Bosnio", "Bosniaque", "Bosnisch", "Bosniaco", "ボスニア語", "보스니아어", "боснийский", "Bośniacki", "Bosnisch", "Bosniska", "Boşnakça", "боснійська", "Bosnyák", "Bosenština", "波斯尼亚语", "波士尼亞語"]),
    ("brazilian", ["Portuguese - Brazil", "Português (Brasil)", "Português (Brasil)", "Portugués de Brasil", "Portugais du Brésil", "Brasilianisches Portugiesisch", "Portoghese - Brasile", "ポルトガル語－ブラジル", "포르투갈어 - 브라질", "португальский — Бразилия", "Portugalski brazylijski", "Braziliaans-Portugees", "Portugisiska – Brasilien", "Brezilya Portekizcesi", "португальська (Бразилія)", "Brazíliai portugál", "Brazilská portugalština", "葡萄牙语 - 巴西", "葡萄牙文 - 巴西"]),
    ("bulgarian", ["Bulgarian", "Búlgaro", "Búlgaro", "Búlgaro", "Bulgare", "Bulgarisch", "Bulgaro", "ブルガリア語", "불가리아어", "болгарский", "Bułgarski", "Bulgaars", "Bulgariska", "Bulgarca", "болгарська", "Bolgár", "Bulharština", "保加利亚语", "保加利亞文"]),
    ("catalan", ["Catalan", "Catalão", "Catalão", "Catalán", "Catalan", "Katalanisch", "Catalano", "カタルーニャ語", "카탈로니아어", "каталанский", "Kataloński", "Catalaans", "Katalanska", "Katalanca", "каталонська", "Katalán", "Katalánština", "加泰罗尼亚语", "加泰隆語"]),
    ("cherokee", ["Cherokee", "Cherokee", "Cherokee", "Cheroqui", "Cherokee", "Cherokee", "Cherokee", "チェロキー語", "체로키어", "чероки", "Czirokeski", "Cherokee", "Cherokesiska", "Çeroki Dili", "черокі", "Cseroki", "Čerokézština", "切诺基语", "切羅基語"]),
    ("croatian", ["Croatian", "Croata", "Croata", "Croata", "Croate", "Kroatisch", "Croato", "クロアチア語", "크로아티아어", "хорватский", "Chorwacki", "Kroatisch", "Kroatiska", "Hırvatça", "хорватська", "Horvát", "Chorvatština", "克罗地亚语", "克羅埃西亞語"]),
    ("czech", ["Czech", "Checo", "Tcheco", "Checo", "Tchèque", "Tschechisch", "Ceco", "チェコ語", "체코어", "чешский", "Czeski", "Tsjechisch", "Tjeckiska", "Çekçe", "чеська", "Cseh", "Čeština", "捷克语", "捷克文"]),
    ("danish", ["Danish", "Dinamarquês", "Dinamarquês", "Danés", "Danois", "Dänisch", "Danese", "デンマーク語", "덴마크어", "датский", "Duński", "Deens", "Danska", "Danca", "данська", "Dán", "Dánština", "丹麦语", "丹麥文"]),
    ("dari", ["Dari", "Dari", "Dari", "Darí", "Dari", "Dari", "Dari", "ダリー語", "다리어", "дари", "Dari", "Dari", "Dari", "Darice", "дарі", "Dari", "Darí", "达利语", "達利語"]),
    ("dutch", ["Dutch", "Holandês", "Holandês", "Holandés", "Néerlandais", "Niederländisch", "Olandese", "オランダ語", "네덜란드어", "нидерландский", "Holenderski", "Nederlands", "Nederländska", "Felemenkçe", "нідерландська", "Holland", "Nizozemština", "荷兰语", "荷蘭文"]),
    ("english", ["English", "Inglês", "Inglês", "Inglés", "Anglais", "Englisch", "Inglese", "英語", "영어", "английский", "Angielski", "Engels", "Engelska", "İngilizce", "англійська", "Angol", "Angličtina", "英语", "英文"]),
    ("estonian", ["Estonian", "Estónio", "Estoniano", "Estonio", "Estonien", "Estnisch", "Estone", "エストニア語", "에스토니아어", "эстонский", "Estoński", "Estisch", "Estniska", "Estonca", "естонська", "Észt", "Estonština", "爱沙尼亚语", "愛沙尼亞語"]),
    ("filipino", ["Filipino", "Filipino", "Filipino", "Filipino", "Filipino", "Filipino", "Filippino", "フィリピン語", "필리핀어", "филиппинский", "Filipiński", "Filipĳns", "Filippinska", "Filipince", "філіппінська", "Filippínó", "Filipínština", "菲律宾语", "菲律賓語"]),
    ("finnish", ["Finnish", "Finlandês", "Finlandês", "Finés", "Finnois", "Finnisch", "Finlandese", "フィンランド語", "핀란드어", "финский", "Fiński", "Fins", "Finska", "Fince", "фінська", "Finn", "Finština", "芬兰语", "芬蘭文"]),
    ("french", ["French", "Francês", "Francês", "Francés", "Français", "Französisch", "Francese", "フランス語", "프랑스어", "французский", "Francuski", "Frans", "Franska", "Fransızca", "французька", "Francia", "Francouzština", "法语", "法文"]),
    ("galician", ["Galician", "Galego", "Galego", "Gallego", "Galicien", "Galizisch", "Galiziano", "ガリシア語", "갈리시아어", "галисийский", "Galicyjski", "Galicisch", "Galiciska", "Galiçyaca", "галісійська", "Galíciai", "Galicijština", "加利西亚语", "加利西亞語"]),
    ("georgian", ["Georgian", "Georgiano", "Georgiano", "Georgiano", "Géorgien", "Georgisch", "Georgiano", "ジョージア語", "조지아어", "грузинский", "Gruziński", "Georgisch", "Georgiska", "Gürcüce", "грузинська", "Grúz", "Gruzínština", "格鲁吉亚语", "喬治亞語"]),
    ("german", ["German", "Alemão", "Alemão", "Alemán", "Allemand", "Deutsch", "Tedesco", "ドイツ語", "독일어", "немецкий", "Niemiecki", "Duits", "Tyska", "Almanca", "німецька", "Német", "Němčina", "德语", "德文"]),
    ("greek", ["Greek", "Grego", "Grego", "Griego", "Grec", "Griechisch", "Greco", "ギリシャ語", "그리스어", "греческий", "Grecki", "Grieks", "Grekiska", "Yunanca", "грецька", "Görög", "Řečtina", "希腊语", "希臘文"]),
    ("gujarati", ["Gujarati", "Guzarate", "Guzerate", "Guyaratí", "Goudjarati", "Gujarati", "Gujarati", "グジャラート語", "구자라트어", "гуджарати", "Gudżarati", "Gujarati", "Gujarati", "Gucaratça", "гуджараті", "Gudzsaráti", "Gudžarátština", "古吉拉特语", "古吉拉特語"]),
    ("gurmukhi", ["Punjabi (Gurmukhi)", "Punjabi (Gurmukhi)", "Panjábi (Gurmukhi)", "Punyabí (gurmují)", "Pendjabi (gurmukhi)", "Panjabi (Gurmukhi)", "Punjabi (Gurmukhi)", "パンジャブ語（グルムキー語）", "펀자브어(구르무키 문자)", "панджаби (гурмукхи)", "Pendżabski (gurmukhi)", "Punjabi (Gurmukhi)", "Punjabi (gurmukhi)", "Pencap dili", "пенджабська (ґурмукхі)", "Pandzsábi (gurmukhi)", "Paňdžábština (Gurmukhi)", "旁遮普语（古尔穆基语）", "旁遮普語（古木基文）"]),
    ("hausa", ["Hausa", "Haúça", "Hauçá", "Hausa", "Haoussa", "Hausa", "Hausa", "ハウサ語", "하우사어", "хауса", "Hausa", "Hausa", "Hausa", "Hausaca", "хауса", "Hausza", "Hauština", "豪萨语", "豪薩語"]),
    ("hebrew", ["Hebrew", "Hebraico", "Hebraico", "Hebreo", "Hébreu", "Hebräisch", "Ebraico", "ヘブライ語", "히브리어", "иврит", "Hebrajski", "Hebreeuws", "Hebreiska", "İbranice", "іврит", "Héber", "Hebrejština", "希伯来语", "希伯來文"]),
    ("hindi", ["Hindi", "Hindi", "Hindi", "Hindi", "Hindi", "Hindi", "Hindi", "ヒンディー語", "힌디어", "хинди", "Hindi", "Hindi", "Hindi", "Hintçe", "гінді", "Hindi", "Hindština", "印地语", "印地語"]),
    ("hungarian", ["Hungarian", "Húngaro", "Húngaro", "Húngaro", "Hongrois", "Ungarisch", "Ungherese", "ハンガリー語", "헝가리어", "венгерский", "Węgierski", "Hongaars", "Ungerska", "Macarca", "угорська", "Magyar", "Maďarština", "匈牙利语", "匈牙利文"]),
    ("icelandic", ["Icelandic", "Islandês", "Islandês", "Islandés", "Islandais", "Isländisch", "Islandese", "アイスランド語", "아이슬란드어", "исландский", "Islandzki", "Ĳslands", "Isländska", "İzlandaca", "ісландська", "Izlandi", "Islandština", "冰岛语", "冰島文"]),
    ("igbo", ["Igbo", "Igbo", "Igbo", "Igbo", "Igbo", "Igbo", "Igbo", "イボ語", "이보어", "игбо", "Igbo", "Igbo", "Igbo", "İgbo dili", "іґбо", "Igbó", "Igboština", "伊博语", "伊博語"]),
    ("indonesian", ["Indonesian", "Indonésio", "Indonésio", "Indonesio", "Indonésien", "Indonesisch", "Indonesiano", "インドネシア語", "인도네시아어", "индонезийский", "Indonezyjski", "Indonesisch", "Indonesiska", "Endonezce", "індонезійська", "Indonéz", "Indonéština", "印度尼西亚语", "印尼語"]),
    ("irish", ["Irish", "Irlandês", "Irlandês", "Irlandés", "Irlandais", "Irisch", "Irlandese", "アイルランド語", "아일랜드어", "ирландский", "Irlandzki", "Iers", "Iriska", "İrlandaca", "ірландська", "Ír", "Irština", "爱尔兰语", "愛爾蘭文"]),
    ("italian", ["Italian", "Italiano", "Italiano", "Italiano", "Italien", "Italienisch", "Italiano", "イタリア語", "이탈리아어", "итальянский", "Włoski", "Italiaans", "Italienska", "İtalyanca", "італійська", "Olasz", "Italština", "意大利语", "義大利文"]),
    ("japanese", ["Japanese", "Japonês", "Japonês", "Japonés", "Japonais", "Japanisch", "Giapponese", "日本語", "일본어", "японский", "Japoński", "Japans", "Japanska", "Japonca", "японська", "Japán", "Japonština", "日语", "日文"]),
    ("kannada", ["Kannada", "Canarim", "Canarês", "Canarés", "Kannada", "Kannada", "Kannada", "カンナダ語", "칸나다어", "каннада", "Kannada", "Kanarees", "Kannada", "Kannada dili", "каннада", "Kannada", "Kannadština", "卡纳达语", "康納達文"]),
    ("kazakh", ["Kazakh", "Cazaque", "Cazaque", "Kazajo", "Kazakh", "Kasachisch", "Kazaco", "カザフ語", "카자흐어", "казахский", "Kazachski", "Kazachs", "Kazakiska", "Kazakça", "казахська", "Kazah", "Kazaština", "哈萨克语", "哈薩克語"]),
    ("khmer", ["Khmer", "Khmer", "Khmer", "Jemer", "Khmer", "Khmer", "Khmer", "クメール語", "크메르어", "кхмерский", "Khmerski", "Khmer", "Khmer", "Kmer dili", "кхмерська", "Khmer", "Khmerština", "高棉语", "高棉文"]),
    ("kiche", ["K'iche'", "Quiché", "Quiché", "Quiché", "K'iche'", "K’iche’", "K'iche'", "キチェ語", "끼체어", "киче", "Kicze", "K'iche'", "Quiché", "Kiçece", "кіче", "Kicse", "K'iche'", "基切语", "基切語"]),
    ("kinyarwanda", ["Kinyarwanda", "Quiniaruanda", "Quiniaruanda", "Kiñaruanda", "Rwanda", "Kinyarwanda", "Kinyarwanda", "ルワンダ語", "키냐르완다어", "киньяруанда", "Ruanda-rundi", "Kinyarwanda", "Rwanda", "Ruandaca", "руандійська", "Ruandai", "Rwandština", "基尼亚卢旺达语", "盧安達語"]),
    ("konkani", ["Konkani", "Concani", "Concani", "Konkaní", "Konkani", "Konkani", "Konkani", "コンカニ語", "콘칸어", "конкани", "Konkani", "Konkani", "Konkani", "Konkani dili", "конкані", "Konkáni", "Kónkanština", "孔卡尼语", "孔卡尼語"]),
    ("koreana", ["Korean", "Coreano", "Coreano", "Coreano", "Coréen", "Koreanisch", "Coreano", "韓国語", "한국어", "корейский", "Koreański", "Koreaans", "Koreanska", "Korece", "корейська", "Koreai", "Korejština", "韩语", "韓文"]),
    ("kyrgyz", ["Kyrgyz", "Quirguiz", "Quirguiz", "Kirguís", "Kirghiz", "Kirgisisch", "Kirghiso", "キルギス語", "키르기스어", "кыргызский", "Kirgiski", "Kirgizisch", "Kirgiziska", "Kırgızca", "киргизька", "Kirgiz", "Kyrgyzština", "吉尔吉斯语", "吉爾吉斯語"]),
    ("latam", ["Spanish - Latin America", "Espanhol (América Latina)", "Espanhol (América Latina)", "Español de Hispanoamérica", "Espagnol - Amérique latine", "Spanisch – Lateinamerika", "Spagnolo - America Latina", "スペイン語－ラテンアメリカ", "스페인어 - 중남미", "испанский — Латинская Америка", "Hiszpański latynoamerykański", "Spaans - Latijns-Amerika", "Spanska – Latinamerika", "Latin Amerika İspanyolcası", "іспанська (Латинська Америка)", "Latin-amerikai spanyol", "Latin. španělština", "西班牙语 - 拉丁美洲", "西班牙文 - 拉丁美洲"]),
    ("latvian", ["Latvian", "Letão", "Letão", "Letón", "Letton", "Lettisch", "Lettone", "ラトビア語", "라트비아어", "латвийский", "Łotewski", "Lets", "Lettiska", "Letonca", "латвійська", "Lett", "Lotyština", "拉脱维亚语", "拉脫維亞文"]),
    ("lithuanian", ["Lithuanian", "Lituano", "Lituano", "Lituano", "Lituanien", "Litauisch", "Lituano", "リトアニア語", "리투아니아어", "литовский", "Litewski", "Litouws", "Litauiska", "Litvanyaca", "литовська", "Litván", "Litevština", "立陶宛语", "立陶宛文"]),
    ("luxembourgish", ["Luxembourgish", "Luxemburguês", "Luxemburguês", "Luxemburgués", "Luxembourgeois", "Luxemburgisch", "Lussemburghese", "ルクセンブルク語", "룩셈부르크어", "люксембургский", "Luksemburski", "Luxemburgs", "Luxemburgiska", "Lüksemburgca", "люксембурзька", "Luxemburgi", "Lucemburština", "卢森堡语", "盧森堡文"]),
    ("macedonian", ["Macedonian", "Macedónio", "Macedônio", "Macedonio", "Macédonien", "Mazedonisch", "Macedone", "マケドニア語", "마케도니아어", "македонский", "Macedoński", "Macedonisch", "Makedonska", "Makedonca", "македонська", "Macedón", "Makedonština", "马其顿语", "馬其頓語"]),
    ("malay", ["Malay", "Malaio", "Malaio", "Malayo", "Malais", "Malaiisch", "Malese", "マレー語", "말레이어", "малайский", "Malajski", "Maleis", "Malaysiska", "Malayca", "малайська", "Maláj", "Malajština", "马来语", "馬來文"]),
    ("malayalam", ["Malayalam", "Malaiala", "Malaiala", "Malabar", "Malayalam", "Malayalam", "Malayalam", "マラヤーラム語", "말라얄람어", "малаялам", "Malajalam", "Malayalam", "Malayalam", "Malayalamca", "малаялам", "Malajálam", "Malajálamština", "马拉雅拉姆语", "馬拉雅拉姆語"]),
    ("maltese", ["Maltese", "Maltês", "Maltês", "Maltés", "Maltais", "Maltesisch (Malti)", "Maltese", "マルタ語", "몰타어", "мальтийский", "Maltański", "Maltees", "Maltesiska", "Maltaca", "мальтійська", "Máltai", "Maltština", "马耳他语", "馬爾他文"]),
    ("maori", ["Maori", "Maori", "Maori", "Maorí", "Maori", "Maori", "Maori", "マオリ語", "마오리어", "маори", "Maoryjski", "Maori", "Maori", "Maori Dili", "маорі", "Maori", "Maorština", "毛利语", "毛利語"]),
    ("marathi", ["Marathi", "Marata", "Marata", "Maratí", "Marathe", "Marathi", "Marathi", "マラーティー語", "마라티어", "маратхи", "Marathi", "Marathi", "Marathi", "Marati Dili", "маратхі", "Maráthi", "Maráthština", "马拉地语", "馬拉提語"]),
    ("mongolian", ["Mongolian", "Mongol", "Mongol", "Mongol", "Mongol", "Mongolisch", "Mongolo", "モンゴル語", "몽골어", "монгольский", "Mongolski", "Mongools", "Mongoliska", "Moğolca", "монгольська", "Mongol", "Mongolština", "蒙古语", "蒙古文"]),
    ("nepali", ["Nepali", "Nepalês", "Nepalês", "Nepalí", "Népalais", "Nepalesisch", "Nepalese", "ネパール語", "네팔어", "непальский", "Nepalski", "Nepalees", "Nepali", "Nepalce", "непальська", "Nepáli", "Nepálština", "尼泊尔语", "尼泊爾文"]),
    ("norwegian", ["Norwegian", "Norueguês", "Norueguês", "Noruego", "Norvégien", "Norwegisch", "Norvegese", "ノルウェー語", "노르웨이어", "норвежский", "Norweski", "Noors", "Norska", "Norveççe", "норвезька", "Norvég", "Norština", "挪威语", "挪威文"]),
    ("odia", ["Odia", "Oriá", "Oriá", "Odia", "Odia", "Oriya", "Oriya", "オリヤー語", "오디아어", "одия", "Orija", "Odia", "Oriya", "Oriya dili", "орія", "Orija", "Urijština", "奥迪亚语", "奧里亞文"]),
    ("persian", ["Persian", "Persa", "Persa", "Persa", "Persan", "Persisch", "Persiano", "ペルシア語", "페르시아어", "персидский", "Perski", "Perzisch", "Persiska", "Farsça", "перська", "Perzsa", "Perština", "波斯语", "波斯文"]),
    ("polish", ["Polish", "Polaco", "Polonês", "Polaco", "Polonais", "Polnisch", "Polacco", "ポーランド語", "폴란드어", "польский", "Polski", "Pools", "Polska", "Lehçe", "польська", "Lengyel", "Polština", "波兰语", "波蘭文"]),
    ("portuguese", ["Portuguese - Portugal", "Português (Portugal)", "Português (Portugal)", "Portugués de Portugal", "Portugais du Portugal", "Portugiesisch – Portugal", "Portoghese - Portogallo", "ポルトガル語－ポルトガル", "포르투갈어 - 포르투갈", "португальский — Португалия", "Portugalski", "Portugees - Portugal", "Portugisiska – Portugal", "Portekizce - Portekiz", "португальська (Португалія)", "Portugáliai portugál", "Evropská portugalština", "葡萄牙语 - 葡萄牙", "葡萄牙文 - 葡萄牙"]),
    ("quechua", ["Quechua", "Quéchua", "Quíchua", "Quechua", "Quechua", "Ketschua", "Quechua", "ケチュア語", "케추아어", "кечуа", "Keczua", "Quechua", "Quechua", "Keçuva dili", "кечуа", "Kecsua", "Kečuánština", "盖丘亚语", "克丘亞語"]),
    ("romanian", ["Romanian", "Romeno", "Romeno", "Rumano", "Roumain", "Rumänisch", "Rumeno", "ルーマニア語", "루마니아어", "румынский", "Rumuński", "Roemeens", "Rumänska", "Rumence", "румунська", "Román", "Rumunština", "罗马尼亚语", "羅馬尼亞文"]),
    ("russian", ["Russian", "Russo", "Russo", "Ruso", "Russe", "Russisch", "Russo", "ロシア語", "러시아어", "русский", "Rosyjski", "Russisch", "Ryska", "Rusça", "російська", "Orosz", "Ruština", "俄语", "俄文"]),
    ("schinese", ["Simplified Chinese", "Chinês simplificado", "Chinês simplificado", "Chino simplificado", "Chinois simplifié", "Chinesisch (vereinfacht)", "Cinese semplificato", "中国語（簡体字）", "중국어 간체", "китайский (упр.)", "Chiński uproszczony", "Chinees (vereenvoudigd)", "Förenklad kinesiska", "Basitleştirilmiş Çince", "китайська (спрощена)", "Egyszerűsített kínai", "Zjednodušená čínština", "简体中文", "簡體中文"]),
    ("scots", ["Scots", "Ânglico Escocês", "Ânglico (Escócia)", "Escocés", "Écossais", "Scots", "Scozzese", "スコットランド語", "스코트어", "шотландский (скотс)", "Scots", "Schots", "Lågskotska", "İskoçça", "скотс", "Scots", "Skotština", "苏格兰语", "蘇格蘭語"]),
    ("serbian", ["Serbian", "Sérvio", "Sérvio", "Serbio", "Serbe", "Serbisch", "Serbo", "セルビア語", "세르비아어", "сербский", "Serbski", "Servisch", "Serbiska", "Sırpça", "сербська", "Szerb", "Srbština", "塞尔维亚语", "塞爾維亞文"]),
    ("shahmukhi", ["Punjabi (Shahmukhi)", "Punjabi (Shahmukhi)", "Panjábi (Shahmukhi)", "Punyabí (shahmují)", "Pendjabi (shahmukhi)", "Panjabi (Shahmukhi)", "Punjabi (Shahmukhi)", "パンジャブ語（シャームキー語）", "펀자브어(샤흐무키 문자)", "панджаби (шахмукхи)", "Pendżabski (szachmukhi)", "Punjabi (Shahmukhi)", "Punjabi (shahmukhi)", "Pencap dili (Shahmukhi)", "пенджабська (шахмукхі)", "Pandzsábi (shahmukhi)", "Paňdžábština (Shahmukhi)", "旁遮普语（沙穆基语）", "旁遮普語（沙木基文）"]),
    ("sindhi", ["Sindhi", "Sindi", "Sindi", "Sindi", "Sindhi", "Sindhi", "Sindhi", "シンド語", "신드어", "синдхи", "Sindhi", "Sindhi", "Sindhi", "Sindhî", "синдхі", "Szindhi", "Sindhština", "信德语", "信德語"]),
    ("sinhala", ["Sinhala", "Cingalês", "Cingalês", "Cingalés", "Singhalais", "Singhalesisch", "Cingalese", "シンハラ語", "싱할라어", "сингальский", "Syngaleski", "Singalees", "Singalesiska", "Seylanca", "сингальська", "Szingaléz", "Sinhálština", "僧伽罗语", "僧伽羅文"]),
    ("slovak", ["Slovak", "Eslovaco", "Eslovaco", "Eslovaco", "Slovaque", "Slowakisch", "Slovacco", "スロバキア語", "슬로바키아어", "словацкий", "Słowacki", "Slowaaks", "Slovakiska", "Slovakça", "словацька", "Szlovák", "Slovenština", "斯洛伐克语", "斯洛伐克語"]),
    ("slovenian", ["Slovenian", "Esloveno", "Esloveno", "Esloveno", "Slovène", "Slowenisch", "Sloveno", "スロベニア語", "슬로베니아어", "словенский", "Słoweński", "Sloveens", "Slovenska", "Slovence", "словенська", "Szlovén", "Slovinština", "斯洛文尼亚语", "斯洛維尼亞語"]),
    ("sorani", ["Sorani", "Sorani", "Sorâni", "Sorani (kurdo)", "Sorani", "Sorani", "Soranî", "ソラニー語", "소라니어", "сорани", "Sorani", "Sorani", "Sorani", "Soranice", "сорані", "Kurd", "Sorání", "索拉尼语", "索拉尼語"]),
    ("sotho", ["Sotho", "Sesoto", "Sesoto", "Sesoto", "Sotho", "Sotho", "Sotho", "ソト語", "소토어", "сесото", "Sotho", "Sotho", "Sotho", "Sotho dili", "сесото", "Szotó", "Sesothština", "索托语", "塞索托語"]),
    ("spanish", ["Spanish - Spain", "Espanhol (Espanha)", "Espanhol (Espanha)", "Español de España", "Espagnol - Espagne", "Spanisch – Spanien", "Spagnolo - Spagna", "スペイン語 - スペイン", "스페인어 - 스페인", "испанский — Испания", "Hiszpański", "Spaans - Spanje", "Spanska – Spanien", "Kastilya İspanyolcası", "іспанська (Іспанія)", "Spanyolországi spanyol", "Evropská španělština", "西班牙语 - 西班牙", "西班牙文 - 西班牙"]),
    ("swahili", ["Swahili", "Suaíli", "Suaíli", "Suajili", "Swahili", "Swahili", "Swahili", "スワヒリ語", "스와힐리어", "суахили", "Suahili", "Swahili", "Swahili", "Svahili", "суахілі", "Szuahéli", "Svahilština", "斯瓦希里语", "史瓦希里語"]),
    ("swedish", ["Swedish", "Sueco", "Sueco", "Sueco", "Suédois", "Schwedisch", "Svedese", "スウェーデン語", "스웨덴어", "шведский", "Szwedzki", "Zweeds", "Svenska", "İsveççe", "шведська", "Svéd", "Švédština", "瑞典语", "瑞典文"]),
    ("tajik", ["Tajik", "Tajique", "Tajique", "Tayiko", "Tadjik", "Tadschikisch", "Tagico", "タジク語", "타지크어", "таджикский", "Tadżycki", "Tadzjieks", "Tadzjikiska", "Tacik Dili", "таджицька", "Tádzsik", "Tádžičtina", "塔吉克语", "塔吉克語"]),
    ("tamil", ["Tamil", "Tâmil", "Tâmil", "Tamil", "Tamoul", "Tamilisch", "Tamil", "タミル語", "타밀어", "тамильский", "Tamilski", "Tamil", "Tamil", "Tamilce", "тамільська", "Tamil", "Tamilština", "泰米尔语", "坦米爾文"]),
    ("tatar", ["Tatar", "Tatar", "Tártaro", "Tártaro", "Tatar", "Tatarisch", "Tataro", "タタール語", "타타르어", "татарский", "Tatarski", "Tataars", "Tatariska", "Tatarca", "татарська", "Tatár", "Tatarština", "鞑靼语", "韃靼文"]),
    ("tchinese", ["Traditional Chinese", "Chinês tradicional", "Chinês tradicional", "Chino tradicional", "Chinois traditionnel", "Chinesisch (traditionell)", "Cinese tradizionale", "中国語（繁体字）", "중국어 번체", "китайский (трад.)", "Chiński tradycyjny", "Chinees (traditioneel)", "Traditionell kinesiska", "Geleneksel Çince", "китайська (традиційна)", "Hagyományos kínai", "Tradiční čínština", "繁体中文", "繁體中文"]),
    ("telugu", ["Telugu", "Télego", "Télugo", "Telugu", "Télougou", "Telugu", "Telugu", "テルグ語", "텔루구어", "телугу", "Telugu", "Te\u{ad}loegoe", "Telugiska", "Teluguca", "телуґу", "Telugu", "Telugština", "泰卢固语", "泰盧固文"]),
    ("thai", ["Thai", "Tailandês", "Tailandês", "Tailandés", "Thaï", "Thai", "Tailandese", "タイ語", "태국어", "тайский", "Tajski", "Thai", "Thai", "Tayca", "тайська", "Thai", "Thajština", "泰语", "泰文"]),
    ("tigrinya", ["Tigrinya", "Tigrínia", "Tigrínia", "Tigriña", "Tigrigna", "Tigrinya", "Tigrino", "ティグリニャ語", "티그리냐어", "тигринья", "Tigrinia", "Tigrinya", "Tigrinska", "Tigrinya dili", "тигринья", "Tigrinya", "Tigrajština", "提格里尼亚语", "提格利尼亞語"]),
    ("tswana", ["Tswana", "Tsuana", "Tsuana", "Setsuana", "Tswana", "Tswana", "Tswana", "ツワナ語", "츠와나어", "тсвана", "Tswana", "Tswana", "Tswana", "Tswana dili", "тсвана", "Tswana", "Setswanština", "茨瓦纳语", "札那語"]),
    ("turkish", ["Turkish", "Turco", "Turco", "Turco", "Turc", "Türkisch", "Turco", "トルコ語", "튀르키예어", "турецкий", "Turecki", "Turks", "Turkiska", "Türkçe", "турецька", "Török", "Turečtina", "土耳其语", "土耳其文"]),
    ("turkmen", ["Turkmen", "Turquemeno", "Turcomeno", "Turcomano", "Turkmène", "Turkmenisch", "Turkmeno", "トルクメン語", "투르크멘어", "туркменский", "Turkmeński", "Turkmeens", "Turkmeniska", "Türkmence", "туркменська", "Türkmén", "Turkmenština", "土库曼语", "土庫曼語"]),
    ("ukrainian", ["Ukrainian", "Ucraniano", "Ucraniano", "Ucraniano", "Ukrainien", "Ukrainisch", "Ucraino", "ウクライナ語", "우크라이나어", "украинский", "Ukraiński", "Oekraïens", "Ukrainska", "Ukraynaca", "українська", "Ukrán", "Ukrajinština", "乌克兰语", "烏克蘭文"]),
    ("urdu", ["Urdu", "Urdu", "Urdu", "Urdu", "Ourdou", "Urdu", "Urdu", "ウルドゥー語", "우르두어", "урду", "Urdu", "Urdu", "Urdu", "Urduca", "урду", "Urdu", "Urdština", "乌尔都语", "烏爾都語"]),
    ("uyghur", ["Uyghur", "Uigur", "Uigur", "Uigur", "Ouïgour", "Uigurisch", "Uiguro", "ウイグル語", "위구르어", "уйгурский", "Ujgurski", "Oeigoers", "Uiguriska", "Uygurca", "уйгурська", "Ujgur", "Ujgurština", "维吾尔语", "維吾爾語"]),
    ("uzbek", ["Uzbek", "Usbeque", "Uzbeque", "Uzbeko", "Ouzbek", "Usbekisch", "Uzbeco", "ウズベク語", "우즈베크어", "узбекский", "Uzbecki", "Oezbeeks", "Uzbekiska", "Özbekçe", "узбецька", "Üzbég", "Uzbečtina", "乌兹别克语", "烏茲別克語"]),
    ("valencian", ["Valencian", "Valenciano", "Valenciano", "Valenciano", "Valencien", "Valencianisch", "Valenzano", "バレンシア語", "발렌시아어", "валенскийский", "Walencki", "Valenciaans", "Valencianska", "Valensiyaca", "валенсійська", "Valenciai", "Valencijština", "瓦伦西亚语", "瓦倫西亞語"]),
    ("vietnamese", ["Vietnamese", "Vietnamita", "Vietnamita", "Vietnamita", "Vietnamien", "Vietnamesisch", "Vietnamita", "ベトナム語", "베트남어", "вьетнамский", "Wietnamski", "Vietnamees", "Vietnamesiska", "Vietnamca", "в’єтнамська", "Vietnámi", "Vietnamština", "越南语", "越南文"]),
    ("welsh", ["Welsh", "Galês", "Galês", "Galés", "Gallois", "Walisisch", "Gallese", "ウェールズ語", "웨일스어", "валлийский", "Walijski", "Welsh", "Walesiska", "Galce", "валлійська", "Walesi", "Velština", "威尔士语", "威爾斯語"]),
    ("wolof", ["Wolof", "Uolofe", "Uolofe", "Wólof", "Wolof", "Wolof", "Wolof", "ウォロフ語", "윌로프어", "волоф", "Wolof", "Wolof", "Wolof", "Wolof dili", "волоф", "Volof", "Wolofština", "沃洛夫语", "沃洛夫語"]),
    ("xhosa", ["Xhosa", "Xhosa", "Xossa", "Xhosa", "Xhosa", "isiXhosa", "Xhosa", "コサ語", "코사어", "коса", "Xhosa", "Xhosa", "Xhosa", "Xhosa dili", "кхоса", "Xhosza", "Xhoština", "科萨语", "科薩語"]),
    ("yoruba", ["Yoruba", "Ioruba", "Iorubá", "Yoruba", "Yoruba", "Yoruba", "Yoruba", "ヨルバ語", "요루바어", "йоруба", "Joruba", "Yoruba", "Yoruba", "Yorubaca", "йоруба", "Joruba", "Jorubština", "约鲁巴语", "約魯巴語"]),
    ("zulu", ["Zulu", "Zulu", "Zulu", "Zulú", "Zoulou", "Zulu", "Zulu", "ズールー語", "줄루어", "зулу", "Zulu", "Zoeloe", "Zulu", "Zuluca", "зулу", "Zulu", "Zuluština", "祖鲁语", "祖魯文"]),
];

// Older English labels in Steamworks's language list, and alternate spellings
// of the region/script labels.
const ENGLISH_ALIASES: &[(&str, &str)] = &[
    ("Chinese (Simplified)", "schinese"),
    ("Chinese (Traditional)", "tchinese"),
    ("Portuguese", "portuguese"),
    ("Portuguese-Brazil", "brazilian"),
    ("Spanish", "spanish"),
    ("Spanish-Spain", "spanish"),
    ("Spanish-Latin America", "latam"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_locale_label_maps_to_its_distinct_stable_id() {
        for (id, labels) in LANGUAGES {
            assert_eq!(supported_language_name(id), Some(labels[0]));
            for (locale, label) in LOCALES.iter().zip(labels) {
                assert_eq!(supported_language_label(id, locale), Some(*label));
                assert_eq!(supported_language_id(label), Some(*id), "{label}");
            }
        }
        for (label, id) in ENGLISH_ALIASES {
            assert_eq!(supported_language_id(label), Some(*id));
        }
        assert_eq!(supported_language_label("schinese", "ja"), Some("中国語（簡体字）"));
        assert_eq!(supported_language_label("japanese", "missing"), Some("Japanese"));
        assert_eq!(supported_language_id("Unknown language"), None);
        assert_eq!(supported_language_name("not_a_language"), None);
    }
}
