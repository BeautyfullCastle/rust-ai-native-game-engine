//! The version information of a Windows program: what the Details page of its properties and the task manager show.

use crate::exe_resources::{put16, put32};

/// The longest text of one entry, in characters.
pub const MAX_TEXT: usize = 255;
/// American English and UTF-16: Windows programs in every language use this pair, and it can hold any text.
const LANGUAGE: u16 = 0x409;
const UTF_16: u16 = 1200;

const PRERELEASE: u32 = 2;
const WINDOWS_NT: u32 = 0x4_0004;
const APPLICATION: u32 = 1;

/// What a game says about itself. Texts that are not known are left out.
pub struct About {
    pub title: String,
    /// The version in Cargo.toml, as in `1.2.3` or `1.2.3-beta.1`.
    pub version: String,
    pub company: Option<String>,
    pub copyright: Option<String>,
}

/// The content of the version resource of the program file `file`.
pub fn resource(about: &About, file: &str) -> Vec<u8> {
    let (high, low) = number(&about.version);
    let mut fixed = Vec::new();
    // Everything after `+` is build metadata, where a `-` means nothing.
    let prerelease = about.version.split('+').next().is_some_and(|v| v.contains('-'));
    let flags = if prerelease { PRERELEASE } else { 0 };
    // The file and the product have the same version. The date at the end is not used by Windows.
    put32(&mut fixed, &[0xfeef_04bd, 0x1_0000, high, low, high, low, 0x3f, flags, WINDOWS_NT, APPLICATION, 0, 0, 0]);

    let texts = [
        ("CompanyName", about.company.as_deref()),
        ("FileDescription", Some(about.title.as_str())), // the name in the task manager
        ("FileVersion", Some(&about.version)),
        ("InternalName", Some(file.strip_suffix(".exe").unwrap_or(file))),
        ("LegalCopyright", about.copyright.as_deref()),
        ("OriginalFilename", Some(file)),
        ("ProductName", Some(&about.title)),
        ("ProductVersion", Some(&about.version)),
    ];
    let texts = texts.into_iter().filter_map(|(key, text)| Some(text_block(key, text?))).collect::<Vec<_>>();
    let table = block(&format!("{LANGUAGE:04x}{UTF_16:04x}"), true, 0, &[], &texts);
    let mut translation = Vec::new();
    put16(&mut translation, &[LANGUAGE, UTF_16]);
    let translation = block("Translation", false, 4, &translation, &[]);
    let children = [block("StringFileInfo", true, 0, &[], &[table]), block("VarFileInfo", true, 0, &[], &[translation])];
    block("VS_VERSION_INFO", false, fixed.len(), &fixed, &children)
}

/// `major.minor.patch.0` as the two numbers Windows compares. Each part has 16 bits; a larger one becomes the largest.
fn number(version: &str) -> (u32, u32) {
    let core = version.split(['-', '+']).next().unwrap_or_default();
    let mut parts = core.split('.').map(|part| part.parse::<u64>().unwrap_or(0).min(0xffff) as u32);
    let mut next = || parts.next().unwrap_or(0);
    (next() << 16 | next(), next() << 16)
}

fn text_block(key: &str, text: &str) -> Vec<u8> {
    let value = wide(text);
    block(key, true, value.len() / 2, &value, &[]) // the length of a text is in UTF-16 units
}

/// One node: its length, the length and kind of its value, its key, its value and its children, each on 4 bytes.
fn block(key: &str, text: bool, value_length: usize, value: &[u8], children: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    put16(&mut out, &[0, value_length as u16, u16::from(text)]);
    out.extend(wide(key));
    for part in [value].into_iter().chain(children.iter().map(Vec::as_slice)).filter(|part| !part.is_empty()) {
        out.resize(out.len().next_multiple_of(4), 0);
        out.extend(part);
    }
    let length = out.len() as u16; // at most five texts of `MAX_TEXT` characters: far below the limit
    out[..2].copy_from_slice(&length.to_le_bytes());
    out
}

fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get16(bytes: &[u8], at: usize) -> usize {
        usize::from(u16::from_le_bytes([bytes[at], bytes[at + 1]]))
    }

    /// Reads a node as Windows does and lists `path = value` of it and of everything below it.
    fn read(node: &[u8], path: &str, found: &mut Vec<(String, Vec<u8>)>) {
        assert_eq!(get16(node, 0), node.len());
        let units: Vec<u16> = (6..).step_by(2).map(|at| get16(node, at) as u16).take_while(|unit| *unit != 0).collect();
        let path = format!("{path}/{}", String::from_utf16(&units).unwrap());
        let start = (6 + 2 * units.len() + 2).next_multiple_of(4);
        let length = get16(node, 2) * if get16(node, 4) == 1 { 2 } else { 1 };
        if length > 0 {
            found.push((path.clone(), node[start..start + length].to_vec()));
        }
        let mut at = (start + length).next_multiple_of(4);
        while at < node.len() {
            let end = at + get16(node, at);
            read(&node[at..end], &path, found);
            at = end.next_multiple_of(4);
        }
    }

    fn about(version: &str) -> About {
        About { title: "별 줍기 ⭐".into(), version: version.into(), company: None, copyright: None }
    }

    #[test]
    fn windows_reads_back_every_text() {
        let mut about = about("1.20.3");
        let texts = |about: &About| {
            let mut found = Vec::new();
            read(&resource(about, "star_pick.exe"), "", &mut found);
            assert_eq!(found.remove(0).0, "/VS_VERSION_INFO");
            assert_eq!(found.pop().unwrap(), ("/VS_VERSION_INFO/VarFileInfo/Translation".into(), vec![9, 4, 0xb0, 4]));
            let text = |(path, value): (String, Vec<u8>)| {
                let key = path.strip_prefix("/VS_VERSION_INFO/StringFileInfo/040904b0/").expect("the table of the translation").to_string();
                let units: Vec<u16> = (0..value.len()).step_by(2).map(|at| get16(&value, at) as u16).collect();
                (key, String::from_utf16(&units).unwrap().strip_suffix('\0').expect("a zero at the end").to_string())
            };
            found.into_iter().map(text).collect::<Vec<_>>()
        };
        let pairs = |list: &[(&str, &str)]| list.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>();
        let known = [
            ("FileDescription", "별 줍기 ⭐"),
            ("FileVersion", "1.20.3"),
            ("InternalName", "star_pick"),
            ("OriginalFilename", "star_pick.exe"),
            ("ProductName", "별 줍기 ⭐"),
            ("ProductVersion", "1.20.3"),
        ];
        assert_eq!(texts(&about), pairs(&known));
        about.company = Some("Ann".into());
        about.copyright = Some("© 2026 Ann".into());
        let all = texts(&about);
        assert_eq!(all.len(), 8);
        assert!(pairs(&[("CompanyName", "Ann"), ("LegalCopyright", "© 2026 Ann")]).iter().all(|pair| all.contains(pair)));
    }

    #[test]
    fn the_longest_texts_fit() {
        let long = "⭐🎮".chars().cycle().take(MAX_TEXT).collect::<String>();
        let about = About { title: long.clone(), version: long.clone(), company: Some(long.clone()), copyright: Some(long.clone()) };
        read(&resource(&about, &long), "", &mut Vec::new());
    }

    #[test]
    fn the_version_becomes_four_numbers() {
        for (version, wanted, prerelease) in [
            ("1.20.3", (0x1_0014, 0x3_0000), 0),
            ("1.2.3-beta.4", (0x1_0002, 0x3_0000), PRERELEASE),
            ("1.2.3+build-5", (0x1_0002, 0x3_0000), 0),
            ("70000.0.99999999999", (0xffff_0000, 0xffff_0000), 0),
        ] {
            assert_eq!(number(version), wanted, "{version}");
            let mut found = Vec::new();
            read(&resource(&about(version), "a.exe"), "", &mut found);
            let fixed: Vec<u32> = found[0].1.chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect();
            assert_eq!(fixed[..6], [0xfeef_04bd, 0x1_0000, wanted.0, wanted.1, wanted.0, wanted.1], "{version}");
            assert_eq!((fixed.len(), fixed[7]), (13, prerelease), "{version}");
        }
    }
}
