//! AMD64 PE32+ executable admission, shared with the static starter bundle.

const MAX_PE_BYTES: usize = 512 * 1024 * 1024;
const MAX_PE_SECTIONS: usize = 96;

pub(crate) fn validate_pe(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() < 64 || bytes.len() > MAX_PE_BYTES || bytes.get(..2) != Some(b"MZ") {
        return Err("runtime is not a bounded PE executable".into());
    }
    let pe_offset = usize::try_from(read_u32(bytes, 0x3c)?).map_err(|_| "invalid PE offset")?;
    let file_header = pe_offset.checked_add(4).ok_or("invalid PE offset")?;
    if bytes.get(pe_offset..file_header) != Some(b"PE\0\0") {
        return Err("runtime has no PE signature".into());
    }
    let machine = read_u16(bytes, file_header)?;
    let section_count = usize::from(read_u16(bytes, file_header + 2)?);
    let optional_size = usize::from(read_u16(bytes, file_header + 16)?);
    let characteristics = read_u16(bytes, file_header + 18)?;
    if machine != 0x8664
        || section_count == 0
        || section_count > MAX_PE_SECTIONS
        || characteristics & 0x0002 == 0
        || characteristics & 0x2000 != 0
    {
        return Err("runtime must be an AMD64 executable and not a DLL".into());
    }
    let optional = file_header
        .checked_add(20)
        .ok_or("invalid PE header size")?;
    if optional_size < 112 || read_u16(bytes, optional)? != 0x20b {
        return Err("runtime must use the PE32+ optional header".into());
    }
    let entry_point = read_u32(bytes, optional + 16)?;
    let section_alignment = read_u32(bytes, optional + 32)?;
    let file_alignment = read_u32(bytes, optional + 36)?;
    let image_size = read_u32(bytes, optional + 56)?;
    let headers_size = read_u32(bytes, optional + 60)?;
    let directory_count = read_u32(bytes, optional + 108)? as usize;
    if entry_point == 0
        || !is_power_of_two(section_alignment)
        || !is_power_of_two(file_alignment)
        || section_alignment < file_alignment
        || !(512..=65_536).contains(&file_alignment)
        || image_size == 0
        || image_size > 2_147_483_648
        || headers_size == 0
        || headers_size as usize > bytes.len()
        || headers_size % file_alignment != 0
        || image_size % section_alignment != 0
        || directory_count > optional_size.saturating_sub(112) / 8
    {
        return Err("runtime PE alignment or image bounds are invalid".into());
    }
    let section_table = optional
        .checked_add(optional_size)
        .ok_or("invalid PE optional header size")?;
    let section_table_end = section_table
        .checked_add(
            section_count
                .checked_mul(40)
                .ok_or("invalid section count")?,
        )
        .ok_or("invalid PE section table")?;
    if section_table_end > bytes.len() || section_table_end > headers_size as usize {
        return Err("runtime PE section table is truncated".into());
    }
    let mut raw_ranges = Vec::with_capacity(section_count);
    let mut virtual_ranges = Vec::with_capacity(section_count);
    let mut executable_entry = false;
    for section_index in 0..section_count {
        let section = section_table + section_index * 40;
        let virtual_size = read_u32(bytes, section + 8)?;
        let virtual_address = read_u32(bytes, section + 12)?;
        let raw_size = read_u32(bytes, section + 16)?;
        let raw_pointer = read_u32(bytes, section + 20)?;
        let flags = read_u32(bytes, section + 36)?;
        if virtual_address % section_alignment != 0 {
            return Err("runtime PE section alignment is invalid".into());
        }
        let mapped_size = virtual_size.max(raw_size);
        let virtual_end = virtual_address
            .checked_add(mapped_size)
            .ok_or("runtime PE virtual section overflows")?;
        if virtual_address < headers_size || virtual_end > image_size || mapped_size == 0 {
            return Err("runtime PE virtual section is outside the image".into());
        }
        virtual_ranges.push((virtual_address, virtual_end));
        if raw_size != 0 {
            let raw_end = raw_pointer
                .checked_add(raw_size)
                .ok_or("runtime PE raw section overflows")?;
            if raw_pointer < headers_size
                || raw_pointer % file_alignment != 0
                || raw_size % file_alignment != 0
                || raw_end as usize > bytes.len()
            {
                return Err("runtime PE raw section is outside the file".into());
            }
            raw_ranges.push((raw_pointer, raw_end));
        } else if raw_pointer != 0 {
            return Err("runtime PE empty raw section has a nonzero offset".into());
        }
        if flags & 0x2000_0000 != 0 && entry_point >= virtual_address && entry_point < virtual_end {
            executable_entry = true;
        }
    }
    if !executable_entry || ranges_overlap(&mut raw_ranges) || ranges_overlap(&mut virtual_ranges) {
        return Err("runtime PE section layout or entry point is invalid".into());
    }
    Ok(())
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16, String> {
    let end = offset.checked_add(2).ok_or("invalid PE offset")?;
    let field = bytes.get(offset..end).ok_or("truncated PE field")?;
    Ok(u16::from_le_bytes([field[0], field[1]]))
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, String> {
    let end = offset.checked_add(4).ok_or("invalid PE offset")?;
    let field = bytes.get(offset..end).ok_or("truncated PE field")?;
    Ok(u32::from_le_bytes([field[0], field[1], field[2], field[3]]))
}

fn is_power_of_two(value: u32) -> bool {
    value != 0 && value.is_power_of_two()
}

fn ranges_overlap(ranges: &mut [(u32, u32)]) -> bool {
    ranges.sort_unstable_by_key(|range| range.0);
    ranges.windows(2).any(|pair| pair[0].1 > pair[1].0)
}
