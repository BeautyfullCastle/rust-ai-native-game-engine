//! The resources of a Windows program: its icon, which Explorer, shortcuts and the task bar show for the file, and its
//! version information (`exe_version`).
//! Adds a resource section to a program that is already linked, so a game project needs no build script and no
//! resource compiler. The same input always give the same bytes.

/// The largest side in the picture, the limit of the window icon too.
const MAX_SIDE: u32 = 1024;
/// The sides Windows asks for, small to large. One larger than the picture is left out: Windows scales up itself.
const SIDES: [u32; 6] = [16, 24, 32, 48, 64, 256];
/// Up to this side an icon is stored as a plain bitmap, which every icon reader knows; larger ones as PNG.
const LARGEST_BITMAP: u32 = 64;

const RT_ICON: u32 = 3;
const RT_GROUP_ICON: u32 = 14;
const RT_VERSION: u32 = 16;
const ENGLISH_US: u32 = 0x409;
const SUBFOLDER: u32 = 1 << 31;

/// Offsets inside the PE32+ headers, from the start of the optional header.
const OPTIONAL: usize = 24;
const INITIALIZED_DATA: usize = 8;
const SECTION_ALIGNMENT: usize = 32;
const FILE_ALIGNMENT: usize = 36;
const IMAGE_SIZE: usize = 56;
const HEADERS_SIZE: usize = 60;
const CHECKSUM: usize = 64;
const DIRECTORY_COUNT: usize = 108;
const DIRECTORIES: usize = 112;
const RESOURCES: usize = DIRECTORIES + 2 * 8;
const SIGNATURE: usize = DIRECTORIES + 4 * 8;
const SECTION_HEADER: usize = 40;
/// Initialized data that is only read.
const READ_ONLY_DATA: u32 = 0x4000_0040;

/// Whether these are the bytes of a Windows program.
pub fn is_windows_program(program: &[u8]) -> bool {
    program.starts_with(b"MZ")
}

/// The icon in every size, small to large: the side and the content of each.
pub type Icons = Vec<(u32, Vec<u8>)>;

/// Makes the icon from a PNG picture.
pub fn icons(png: &[u8]) -> Result<Icons, String> {
    let (side, pixels) = decode(png)?;
    let mut sides: Vec<u32> = SIDES.into_iter().filter(|s| *s <= side).collect();
    let largest = side.min(256);
    if sides.last() != Some(&largest) {
        sides.push(largest);
    }
    sides
        .into_iter()
        .map(|to| {
            let small = shrink(&pixels, side, to);
            let bytes = if to <= LARGEST_BITMAP { bitmap(&small, to) } else { encode(&small, to)? };
            Ok((to, bytes))
        })
        .collect()
}

/// Puts the icon (none if empty) and the version information into the program. On an error the program is unchanged.
pub fn add(program: &mut Vec<u8>, icons: &Icons, version: &[u8]) -> Result<(), String> {
    add_section(program, |address| resources(icons, version, address))
}

/// The side and the RGBA pixels of a square picture.
fn decode(png: &[u8]) -> Result<(u32, Vec<u8>), String> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(png));
    decoder.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().map_err(|e| format!("it is not a PNG picture: {e}"))?;
    let (width, height) = (reader.info().width, reader.info().height);
    if width != height || width > MAX_SIDE {
        return Err(format!("the picture is {width}x{height}; an icon is a square of at most {MAX_SIDE}x{MAX_SIDE} pixels"));
    }
    let size = reader.output_buffer_size().ok_or("the picture is too large")?;
    let mut data = vec![0; size];
    let frame = reader.next_frame(&mut data).map_err(|e| format!("the PNG picture is damaged: {e}"))?;
    data.truncate(frame.buffer_size());
    let rgba = match frame.color_type {
        png::ColorType::Rgba => data,
        png::ColorType::GrayscaleAlpha => data.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        other => return Err(format!("the PNG picture has an unknown pixel format {other:?}")),
    };
    Ok((width, rgba))
}

fn encode(rgba: &[u8], side: u32) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, side, side);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let written = encoder.write_header().and_then(|mut writer| writer.write_image_data(rgba));
    written.map_err(|e| format!("cannot write the {side}x{side} icon: {e}"))?;
    Ok(out)
}

/// Averages the area under each new pixel. Clear pixels do not lend their hidden color.
fn shrink(rgba: &[u8], from: u32, to: u32) -> Vec<u8> {
    if from == to {
        return rgba.to_vec();
    }
    let (from, to) = (u64::from(from), u64::from(to));
    // In units of 1/to of an old pixel: new pixel `n` covers n*from..(n+1)*from, old pixel `o` covers o*to..(o+1)*to.
    let covered = |n: u64| {
        let (start, end) = (n * from, (n + 1) * from);
        (start / to..end.div_ceil(to)).map(move |o| (o, end.min((o + 1) * to) - start.max(o * to)))
    };
    let mut out = Vec::with_capacity((to * to * 4) as usize);
    for y in 0..to {
        for x in 0..to {
            let mut color = [0u64; 3];
            let mut alpha = 0;
            for (old_y, height) in covered(y) {
                for (old_x, width) in covered(x) {
                    let at = ((old_y * from + old_x) * 4) as usize;
                    let weight = height * width * u64::from(rgba[at + 3]);
                    alpha += weight;
                    for (sum, value) in color.iter_mut().zip(&rgba[at..at + 3]) {
                        *sum += weight * u64::from(*value);
                    }
                }
            }
            out.extend(color.map(|sum| (sum + alpha / 2).checked_div(alpha).unwrap_or(0) as u8));
            let area = from * from;
            out.push(((alpha + area / 2) / area) as u8);
        }
    }
    out
}

/// The bitmap form of an icon: a header, the rows from the bottom up as BGRA, and a mask of the clear pixels.
fn bitmap(rgba: &[u8], side: u32) -> Vec<u8> {
    let mut out = Vec::new();
    put32(&mut out, &[40, side, side * 2]); // the height counts the mask too
    put16(&mut out, &[1, 32]);
    put32(&mut out, &[0; 6]);
    let row = side as usize * 4;
    for line in rgba.chunks_exact(row).rev() {
        out.extend(line.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]));
    }
    for line in rgba.chunks_exact(row).rev() {
        let mut bits = vec![0u8; side.div_ceil(32) as usize * 4];
        for (x, _) in line.chunks_exact(4).enumerate().filter(|(_, p)| p[3] == 0) {
            bits[x / 8] |= 0x80 >> (x % 8);
        }
        out.extend(bits);
    }
    out
}

/// The content of a resource section at `address`: type, then number, then language, then the data.
fn resources(icons: &Icons, version: &[u8], address: u32) -> Vec<u8> {
    let mut group = Vec::new();
    put16(&mut group, &[0, 1, icons.len() as u16]);
    for (number, (side, bytes)) in (1u16..).zip(icons) {
        let side = *side as u8; // 256 is written as 0
        group.extend([side, side, 0, 0]);
        put16(&mut group, &[1, 32]);
        put32(&mut group, &[bytes.len() as u32]);
        put16(&mut group, &[number]);
    }
    // Windows searches the types by halves, so they stay in this order. The numbers of each start at 1.
    let types: Vec<(u32, Vec<&[u8]>)> = [
        (RT_ICON, icons.iter().map(|(_, bytes)| bytes.as_slice()).collect()),
        (RT_GROUP_ICON, if icons.is_empty() { Vec::new() } else { vec![group.as_slice()] }),
        (RT_VERSION, vec![version]),
    ]
    .into_iter()
    .filter(|(_, items): &(u32, Vec<&[u8]>)| !items.is_empty())
    .collect();
    let data: Vec<&[u8]> = types.iter().flat_map(|(_, items)| items.iter().copied()).collect();

    let folder = |entries: usize| 16 + 8 * entries as u32;
    let numbers = folder(types.len());
    let languages = numbers + types.iter().map(|(_, items)| folder(items.len())).sum::<u32>();
    let entries = languages + folder(1) * data.len() as u32;
    let first = entries + 16 * data.len() as u32;

    let mut out = Vec::new();
    let put_folder = |out: &mut Vec<u8>, entries: &[(u32, u32)]| {
        put32(out, &[0, 0, 0]);
        put16(out, &[0, entries.len() as u16]);
        entries.iter().for_each(|(id, at)| put32(out, &[*id, *at]));
    };
    let mut at = numbers;
    let mut listed = Vec::new();
    for (kind, items) in &types {
        listed.push((*kind, SUBFOLDER | at));
        at += folder(items.len());
    }
    put_folder(&mut out, &listed);
    let mut at = languages;
    for (_, items) in &types {
        let mut listed = Vec::new();
        for number in 1..=items.len() as u32 {
            listed.push((number, SUBFOLDER | at));
            at += folder(1);
        }
        put_folder(&mut out, &listed);
    }
    for index in 0..data.len() as u32 {
        put_folder(&mut out, &[(ENGLISH_US, entries + 16 * index)]);
    }
    let mut at = first;
    for bytes in &data {
        put32(&mut out, &[address + at, bytes.len() as u32, 0, 0]);
        at += (bytes.len() as u32).next_multiple_of(8);
    }
    for bytes in data {
        out.extend(bytes);
        out.resize(out.len().next_multiple_of(8), 0);
    }
    out
}

/// Appends a `.rsrc` section with what `content` returns for its address in memory.
fn add_section(program: &mut Vec<u8>, content: impl FnOnce(u32) -> Vec<u8>) -> Result<(), String> {
    const DAMAGED: &str = "the program is not a 64-bit Windows program";
    let get32 = |at: usize| program.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).ok_or(DAMAGED);
    let get16 = |at: usize| program.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]])).ok_or(DAMAGED);

    let header = get32(0x3c)? as usize;
    if program.get(header..header.saturating_add(4)) != Some(b"PE\0\0") {
        return Err(DAMAGED.into());
    }
    let sections = get16(header + 6)?;
    let optional = header + OPTIONAL;
    if get16(optional)? != 0x20b || get32(optional + DIRECTORY_COUNT)? < 5 {
        return Err(DAMAGED.into());
    }
    if get32(optional + RESOURCES)? != 0 {
        return Err("the program has Windows resources of its own; set the icon and the version where those are made".into());
    }
    if get32(optional + SIGNATURE)? != 0 {
        return Err("the program is signed".into());
    }
    let table = optional + usize::from(get16(header + 20)?);
    let entry = table + usize::from(sections) * SECTION_HEADER;
    let mut end = 0;
    // What follows the table in the file: the headers end there, or the first section starts.
    let mut limit = get32(optional + HEADERS_SIZE)?;
    for at in (table..entry).step_by(SECTION_HEADER) {
        let (size, address, stored, start) = (get32(at + 8)?, get32(at + 12)?, get32(at + 16)?, get32(at + 20)?);
        end = end.max(address.checked_add(size.max(stored)).ok_or(DAMAGED)?);
        if start != 0 {
            limit = limit.min(start);
        }
    }
    let free = program.get(entry..entry + SECTION_HEADER).is_some_and(|bytes| bytes.iter().all(|b| *b == 0));
    if !free || entry + SECTION_HEADER > limit as usize {
        return Err("the program has no room for another section".into());
    }
    let (section_alignment, file_alignment) = (get32(optional + SECTION_ALIGNMENT)?, get32(optional + FILE_ALIGNMENT)?);
    if !section_alignment.is_power_of_two() || !file_alignment.is_power_of_two() {
        return Err(DAMAGED.into());
    }
    const TOO_LARGE: &str = "the program is too large";
    let address = end.checked_next_multiple_of(section_alignment).ok_or(TOO_LARGE)?;
    let start = u32::try_from(program.len()).ok().and_then(|n| n.checked_next_multiple_of(file_alignment)).ok_or(TOO_LARGE)?;
    let mut content = content(address);
    let size = content.len() as u32;
    content.resize(content.len().next_multiple_of(file_alignment as usize), 0);
    let stored = content.len() as u32;
    let image = address.checked_add(size).and_then(|n| n.checked_next_multiple_of(section_alignment)).ok_or(TOO_LARGE)?;
    start.checked_add(stored).ok_or(TOO_LARGE)?;
    let initialized = get32(optional + INITIALIZED_DATA)?.saturating_add(stored);

    // Nothing below fails, so an error above leaves the program as it was.
    let mut set = |at: usize, bytes: &[u8]| program[at..at + bytes.len()].copy_from_slice(bytes);
    let mut section = b".rsrc\0\0\0".to_vec();
    put32(&mut section, &[size, address, stored, start, 0, 0, 0, READ_ONLY_DATA]);
    set(entry, &section);
    set(header + 6, &(sections + 1).to_le_bytes());
    set(optional + INITIALIZED_DATA, &initialized.to_le_bytes());
    set(optional + IMAGE_SIZE, &image.to_le_bytes());
    // Zero means "not computed"; Windows checks it only in drivers and system files.
    set(optional + CHECKSUM, &[0; 4]);
    set(optional + RESOURCES, &address.to_le_bytes());
    set(optional + RESOURCES + 4, &size.to_le_bytes());
    program.resize(start as usize, 0);
    program.append(&mut content);
    Ok(())
}

pub fn put16(out: &mut Vec<u8>, values: &[u16]) {
    values.iter().for_each(|v| out.extend(v.to_le_bytes()));
}

pub fn put32(out: &mut Vec<u8>, values: &[u32]) {
    values.iter().for_each(|v| out.extend(v.to_le_bytes()));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(bytes: &[u8], at: usize) -> usize {
        u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize
    }

    /// The headers of a program with one section of code, as the Microsoft linker lays them out.
    fn program() -> Vec<u8> {
        let mut out = vec![0; 0x600];
        out[..2].copy_from_slice(b"MZ");
        out[0x3c] = 0x80;
        let mut set = |at: usize, value: u32| out[at..at + 4].copy_from_slice(&value.to_le_bytes());
        set(0x80, u32::from_le_bytes(*b"PE\0\0"));
        set(0x84, 1 << 16 | 0x8664); // one section
        set(0x94, 240); // the size of the optional header
        let optional = 0x98;
        set(optional, 0x20b);
        set(optional + SECTION_ALIGNMENT, 0x1000);
        set(optional + FILE_ALIGNMENT, 0x200);
        set(optional + IMAGE_SIZE, 0x3000);
        set(optional + HEADERS_SIZE, 0x400);
        set(optional + CHECKSUM, 77);
        set(optional + DIRECTORY_COUNT, 16);
        let table = optional + 240;
        set(table + 8, 0x1234); // larger in memory than in the file
        set(table + 12, 0x1000);
        set(table + 16, 0x200);
        set(table + 20, 0x400);
        out.push(9); // something after the sections, as debug symbols are
        out
    }

    fn picture(side: u32) -> Vec<u8> {
        encode(&[200, 100, 50, 255].repeat((side * side) as usize), side).unwrap()
    }

    const VERSION: &[u8] = b"version";

    fn add_picture(program: &mut Vec<u8>, png: &[u8]) -> Result<(), String> {
        add(program, &icons(png)?, VERSION)
    }

    /// The data of a resource, found as Windows does: by type, number and any language.
    fn resource(bytes: &[u8], kind: usize, number: usize) -> Vec<u8> {
        let table = 0x98 + 240 + SECTION_HEADER;
        assert_eq!(&bytes[table..table + 8], b".rsrc\0\0\0");
        let (address, start) = (get(bytes, table + 12), get(bytes, table + 20));
        let find = |folder: usize, id: Option<usize>| {
            let at = start + folder;
            let count = usize::from(u16::from_le_bytes([bytes[at + 14], bytes[at + 15]]));
            let entry = (0..count).map(|i| at + 16 + 8 * i).find(|at| id.is_none_or(|id| get(bytes, *at) == id));
            get(bytes, entry.expect("the resource is there") + 4) & !(SUBFOLDER as usize)
        };
        let entry = start + find(find(find(0, Some(kind)), Some(number)), None);
        let data = get(bytes, entry) - address + start;
        bytes[data..data + get(bytes, entry + 4)].to_vec()
    }

    #[test]
    fn a_program_gets_the_icon_in_every_size() {
        let before = program();
        let mut after = before.clone();
        add_picture(&mut after, &picture(300)).unwrap();
        assert_eq!(after[0x86], 2, "one more section");
        let optional = 0x98;
        let table = optional + 240 + SECTION_HEADER;
        // After the code in memory, and after everything in the file.
        assert_eq!((get(&after, table + 12), get(&after, table + 20)), (0x3000, 0x800));
        assert_eq!(get(&after, optional + RESOURCES), 0x3000);
        assert_eq!(get(&after, optional + RESOURCES + 4), get(&after, table + 8));
        assert_eq!(get(&after, optional + IMAGE_SIZE), (0x3000 + get(&after, table + 8)).next_multiple_of(0x1000));
        assert_eq!(get(&after, optional + CHECKSUM), 0);
        assert_eq!(after.len(), 0x800 + get(&after, table + 16));
        assert_eq!(after[0x400..before.len()], before[0x400..], "the rest of the program is as it was");

        let group = resource(&after, RT_GROUP_ICON as usize, 1);
        assert_eq!(group[..6], [0, 0, 1, 0, 6, 0]);
        for (index, side) in SIDES.into_iter().enumerate() {
            let entry = &group[6 + 14 * index..][..14];
            assert_eq!(entry[..8], [side as u8, side as u8, 0, 0, 1, 0, 32, 0]);
            let icon = resource(&after, RT_ICON as usize, usize::from(entry[12]));
            assert_eq!(get(entry, 8), icon.len());
            if side == 256 {
                let (decoded, pixels) = decode(&icon).unwrap();
                assert_eq!((decoded, &pixels[..4]), (256, &[200, 100, 50, 255][..]));
            } else {
                assert_eq!((get(&icon, 4), get(&icon, 8)), (side as usize, 2 * side as usize));
                assert_eq!(icon[40..44], [50, 100, 200, 255], "blue comes first");
                let mask = (side as usize).div_ceil(32) * 4 * side as usize;
                assert_eq!(icon.len(), 40 + (side * side * 4) as usize + mask);
            }
        }

        assert_eq!(resource(&after, RT_VERSION as usize, 1), VERSION);

        let mut again = before;
        add_picture(&mut again, &picture(300)).unwrap();
        assert!(again == after, "the same input gives the same bytes");
    }

    #[test]
    fn a_program_without_a_picture_gets_its_version() {
        let mut bytes = program();
        add(&mut bytes, &Vec::new(), VERSION).unwrap();
        assert_eq!(resource(&bytes, RT_VERSION as usize, 1), VERSION);
        let start = get(&bytes, 0x98 + 240 + SECTION_HEADER + 20);
        assert_eq!(bytes[start + 14], 1, "no empty folder for the icon");
    }

    #[test]
    fn a_small_picture_is_not_scaled_up() {
        for (side, wanted) in [(8, vec![8]), (16, vec![16]), (128, vec![16, 24, 32, 48, 64, 128]), (256, SIDES.to_vec())] {
            let mut bytes = program();
            add_picture(&mut bytes, &picture(side)).unwrap();
            let group = resource(&bytes, RT_GROUP_ICON as usize, 1);
            let sides: Vec<u8> = group[6..].chunks_exact(14).map(|entry| entry[0]).collect();
            assert_eq!(sides, wanted.into_iter().map(|s| s as u8).collect::<Vec<_>>(), "{side}");
        }
    }

    #[test]
    fn clear_pixels_do_not_darken_the_edge() {
        // Left half red, right half clear black. 3 -> 2 cuts the middle column in two.
        let row = [[255, 0, 0, 255], [255, 0, 0, 255], [0, 0, 0, 0]].concat();
        let small = shrink(&row.repeat(3), 3, 2);
        assert_eq!(small, [[255, 0, 0, 255], [255, 0, 0, 85]].concat().repeat(2));
        let mask = bitmap(&[0; 4 * 4], 2)[40 + 16..].to_vec();
        assert_eq!(mask, [0xc0, 0, 0, 0, 0xc0, 0, 0, 0]);
    }

    #[test]
    fn what_cannot_take_an_icon_is_left_as_it_was() {
        let refused = |change: &dyn Fn(&mut Vec<u8>), png: &[u8], why: &str| {
            let mut bytes = program();
            change(&mut bytes);
            let before = bytes.clone();
            let error = add_picture(&mut bytes, png).unwrap_err();
            assert!(error.contains(why), "{error}");
            assert!(bytes == before);
        };
        let good = picture(16);
        let optional = 0x98;
        refused(&|b| b[optional + RESOURCES] = 1, &good, "resources of its own");
        refused(&|b| b[optional + SIGNATURE] = 1, &good, "signed");
        refused(&|b| b[optional] = 0, &good, "not a 64-bit");
        refused(&|b| b.truncate(0x90), &good, "not a 64-bit");
        refused(&|b| b[0x3c..0x40].fill(0xff), &good, "not a 64-bit");
        refused(&|b| b[optional + 240 + SECTION_HEADER + 39] = 1, &good, "no room");
        refused(&|b| b[optional + HEADERS_SIZE..][..4].copy_from_slice(&0x1a0u32.to_le_bytes()), &good, "no room");
        refused(&|_| (), b"text", "not a PNG");
        refused(&|_| (), &good[..good.len() - 20], "damaged");
        refused(&|_| (), &wide(), "2x1");
    }

    fn wide() -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, 2, 1);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.write_header().and_then(|mut w| w.write_image_data(&[1, 2])).unwrap();
        out
    }
}
