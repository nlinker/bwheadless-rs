// PE32 layout for the launcher's own executable. The child enters only
// restore_imports() and game::start(), never the copied launcher's PE entry.
use std::ops::Range;

pub const READ: u32 = 0x4000_0000;
pub const WRITE: u32 = 0x8000_0000;
pub const EXECUTE: u32 = 0x2000_0000;

#[derive(Debug)]
pub struct Section {
    pub bytes: Range<usize>,
    pub flags: u32,
}

pub struct Image {
    pub bytes: Vec<u8>,
    pub headers: Range<usize>,
    pub sections: Vec<Section>,
    pub imports: u32,
    pub iat: Range<usize>,
    preferred_base: u32,
    relocations: Range<usize>,
}

fn word(bytes: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        bytes.get(offset..offset.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn dword(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn range(start: u32, length: u32, limit: usize) -> Option<Range<usize>> {
    let start = start as usize;
    let end = start.checked_add(length as usize)?;
    (end <= limit).then_some(start..end)
}

impl Image {
    pub fn parse(file: &[u8]) -> Result<Self, &'static str> {
        Self::read(file).ok_or("the launcher is not a supported, relocatable x86 PE image")
    }

    fn read(file: &[u8]) -> Option<Self> {
        if file.get(..2)? != b"MZ" {
            return None;
        }
        let pe = dword(file, 0x3c)? as usize;
        if file.get(pe..pe.checked_add(4)?)? != b"PE\0\0"
            || word(file, pe.checked_add(4)?)? != 0x14c
        {
            return None;
        }
        let coff = pe.checked_add(4)?;
        let num_sections = word(file, coff.checked_add(2)?)? as usize;
        let optional_len = word(file, coff.checked_add(16)?)? as usize;
        let optional = coff.checked_add(20)?;
        let optional_end = optional.checked_add(optional_len)?;
        file.get(optional..optional_end)?;
        if optional_len < 208
            || word(file, optional)? != 0x10b
            || dword(file, optional + 32)? != 4096
            || dword(file, optional + 92)? < 14
        {
            return None;
        }
        let preferred_base = dword(file, optional + 28)?;
        let size = dword(file, optional + 56)? as usize;
        let header_len = dword(file, optional + 60)?;
        let headers = range(0, header_len, size)?;
        let section_table =
            optional_end..optional_end.checked_add(num_sections.checked_mul(40)?)?;
        if size == 0 || size > 64 * 1024 * 1024 || section_table.end > headers.end {
            return None;
        }
        let directory = |index| -> Option<Range<usize>> {
            let offset = optional + 96 + index * 8usize;
            range(dword(file, offset)?, dword(file, offset + 4)?, size)
        };
        let imports = directory(1)?;
        let relocations = directory(5)?;
        let iat = directory(12)?;
        if imports.is_empty()
            || relocations.is_empty()
            || iat.is_empty()
            || !directory(13)?.is_empty()
        {
            return None;
        }
        let mut image = vec![0; size];
        image
            .get_mut(headers.clone())?
            .copy_from_slice(file.get(headers.clone())?);

        let mut sections: Vec<Section> = Vec::with_capacity(num_sections);
        for section in section_table.step_by(40) {
            let virtual_size = dword(file, section + 8)?;
            let virtual_address = dword(file, section + 12)?;
            let raw_size = dword(file, section + 16)?;
            let raw_start = dword(file, section + 20)?;
            let flags = dword(file, section + 36)?;
            if virtual_address % 4096 != 0 || (flags & (EXECUTE | WRITE)) == (EXECUTE | WRITE) {
                return None;
            }
            let bytes = range(virtual_address, virtual_size.max(raw_size), size)?;
            if bytes.is_empty() {
                continue;
            }
            if bytes.start < headers.end
                || sections.iter().any(|existing| {
                    existing.bytes.start < bytes.end && bytes.start < existing.bytes.end
                })
            {
                return None;
            }
            if raw_size != 0 {
                let raw = range(raw_start, raw_size, file.len())?;
                let destination = range(virtual_address, raw_size, size)?;
                image.get_mut(destination)?.copy_from_slice(file.get(raw)?);
            }
            sections.push(Section { bytes, flags });
        }
        let has_c_string = |rva: u32| {
            image
                .get(rva as usize..)
                .is_some_and(|tail| tail.contains(&0))
        };
        let mut terminated = false;
        for desc in imports.clone().step_by(20).take(imports.len() / 20) {
            let names = dword(&image, desc)?;
            let name = dword(&image, desc + 12)?;
            let destination = dword(&image, desc + 16)?;
            if name == 0 {
                terminated = true;
                break;
            }
            if !has_c_string(name) || destination == 0 {
                return None;
            }
            let mut read = if names == 0 {
                destination as usize
            } else {
                names as usize
            };
            let mut write = destination as usize;
            loop {
                let import = dword(&image, read)?;
                if import == 0 {
                    break;
                }
                if write < iat.start
                    || write.checked_add(4)? > iat.end
                    || (import & 0x8000_0000 == 0 && !has_c_string(import.checked_add(2)?))
                {
                    return None;
                }
                read = read.checked_add(4)?;
                write = write.checked_add(4)?;
            }
        }
        if !terminated {
            return None;
        }
        Some(Self {
            bytes: image,
            headers,
            sections,
            imports: imports.start as u32,
            iat,
            preferred_base,
            relocations,
        })
    }

    pub fn is_code(&self, rva: u32) -> bool {
        self.sections
            .iter()
            .any(|section| section.flags & EXECUTE != 0 && section.bytes.contains(&(rva as usize)))
    }

    pub fn relocate(&mut self, actual_base: u32) -> Result<(), &'static str> {
        let delta = actual_base.wrapping_sub(self.preferred_base);
        let mut cursor = self.relocations.start;
        while cursor < self.relocations.end {
            let invalid = "invalid relocation block in the launcher";
            let page = dword(&self.bytes, cursor).ok_or(invalid)?;
            let size = dword(&self.bytes, cursor + 4).ok_or(invalid)? as usize;
            if page == 0 && size == 0 {
                break;
            }
            let next = cursor.checked_add(size).ok_or(invalid)?;
            if size < 8 || size % 2 != 0 || next > self.relocations.end {
                return Err(invalid);
            }
            for offset in (cursor + 8..next).step_by(2) {
                let entry = word(&self.bytes, offset).ok_or(invalid)?;
                match entry >> 12 {
                    0 => {}
                    3 => {
                        let at =
                            page.checked_add(u32::from(entry & 0xfff)).ok_or(invalid)? as usize;
                        let value = dword(&self.bytes, at).ok_or(invalid)?;
                        self.bytes[at..at + 4]
                            .copy_from_slice(&value.wrapping_add(delta).to_le_bytes());
                    }
                    _ => return Err("unsupported relocation type in the x86 launcher"),
                }
            }
            cursor = next;
        }
        Ok(())
    }
}

// Runs before the copied image has imports. Keep this function free of
// allocation, static state, formatting, and direct calls to Windows or std.
#[cfg(any(test, all(windows, target_arch = "x86")))]
pub unsafe extern "C" fn restore_imports(
    base: *mut u8,
    imports: u32,
    load_library: unsafe extern "system" fn(*const u8) -> *mut core::ffi::c_void,
    get_proc: unsafe extern "system" fn(*mut core::ffi::c_void, *const u8) -> usize,
) -> u32 {
    let mut descriptor = base.wrapping_add(imports as usize).cast::<u32>();
    loop {
        let name = descriptor.wrapping_add(3).read_unaligned();
        if name == 0 {
            return 1;
        }
        let module = load_library(base.wrapping_add(name as usize));
        if module.is_null() {
            return 0;
        }
        let original = descriptor.read_unaligned();
        let destination = descriptor.wrapping_add(4).read_unaligned();
        let mut read = base
            .wrapping_add(if original == 0 { destination } else { original } as usize)
            .cast::<u32>();
        let mut write = base.wrapping_add(destination as usize).cast::<u32>();
        loop {
            let import = read.read_unaligned();
            if import == 0 {
                break;
            }
            let name_or_ordinal = if import & 0x8000_0000 != 0 {
                (import & 0xffff) as *const u8
            } else {
                base.wrapping_add(import.wrapping_add(2) as usize)
            };
            let address = get_proc(module, name_or_ordinal);
            if address == 0 {
                return 0;
            }
            write.write_unaligned(address as u32);
            write = write.wrapping_add(1);
            read = read.wrapping_add(1);
        }
        descriptor = descriptor.wrapping_add(5);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put16(bytes: &mut [u8], at: usize, value: u16) {
        bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }

    fn put32(bytes: &mut [u8], at: usize, value: u32) {
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn fixture() -> Vec<u8> {
        const PE: usize = 0x80;
        const OPT: usize = PE + 24;
        const SECTIONS: usize = OPT + 224;
        let mut file = vec![0; 0x600];
        file[..2].copy_from_slice(b"MZ");
        put32(&mut file, 0x3c, PE as u32);
        file[PE..PE + 4].copy_from_slice(b"PE\0\0");
        put16(&mut file, PE + 4, 0x14c);
        put16(&mut file, PE + 6, 2);
        put16(&mut file, PE + 20, 224);
        put16(&mut file, OPT, 0x10b);
        put32(&mut file, OPT + 28, 0x400000);
        put32(&mut file, OPT + 32, 4096);
        put32(&mut file, OPT + 56, 0x3000);
        put32(&mut file, OPT + 60, 0x200);
        put32(&mut file, OPT + 92, 16);

        for (index, rva, size) in [(1, 0x2000, 40), (5, 0x2100, 12), (12, 0x2080, 8)] {
            put32(&mut file, OPT + 96 + index * 8, rva);
            put32(&mut file, OPT + 100 + index * 8, size);
        }
        for (index, flags) in [(0, READ | EXECUTE), (1, READ | WRITE)] {
            let header = SECTIONS + index * 40;
            put32(&mut file, header + 8, 0x300);
            put32(&mut file, header + 12, 0x1000 * (index as u32 + 1));
            put32(&mut file, header + 16, 0x200);
            put32(&mut file, header + 20, 0x200 * (index as u32 + 1));
            put32(&mut file, header + 36, flags);
        }
        put32(&mut file, 0x203, 0x402100);
        put32(&mut file, 0x40c, 0x2040); // DLL name
        put32(&mut file, 0x410, 0x2080); // IAT
        file[0x440..0x449].copy_from_slice(b"test.dll\0");
        put32(&mut file, 0x480, 0x2090);
        file[0x492..0x497].copy_from_slice(b"test\0");
        put32(&mut file, 0x500, 0x1000); // relocation page
        put32(&mut file, 0x504, 12);
        put16(&mut file, 0x508, 0x3003); // HIGHLOW at .text + 3
        file
    }

    #[test]
    fn maps_sections_and_rebases_absolute_x86_addresses() {
        let mut image = Image::parse(&fixture()).unwrap();
        assert_eq!(image.headers, 0..0x200);
        assert_eq!(image.sections.len(), 2);
        assert!(image.is_code(0x1003));
        assert!(!image.is_code(0x2100));
        assert_eq!(image.imports, 0x2000);
        assert_eq!(image.iat, 0x2080..0x2088);
        assert_eq!(&image.bytes[0x2200..0x2300], &[0; 0x100]);
        image.relocate(0x730000).unwrap();
        assert_eq!(dword(&image.bytes, 0x1003), Some(0x732100));
        assert_eq!(dword(&image.bytes, 0x2080), Some(0x2090));
    }

    #[test]
    fn restores_named_and_ordinal_imports_with_target_addresses() {
        unsafe extern "system" fn library(name: *const u8) -> *mut core::ffi::c_void {
            if core::ffi::CStr::from_ptr(name.cast()) == c"test.dll" {
                core::ptr::without_provenance_mut(1)
            } else {
                core::ptr::null_mut()
            }
        }
        unsafe extern "system" fn symbol(
            module: *mut core::ffi::c_void,
            name_or_ordinal: *const u8,
        ) -> usize {
            if module.addr() != 1 {
                return 0;
            }
            if name_or_ordinal.addr() == 42 {
                0x1234_5678
            } else if name_or_ordinal.addr() > 0xffff
                && core::ffi::CStr::from_ptr(name_or_ordinal.cast()) == c"test"
            {
                0x4433_2211
            } else {
                0
            }
        }

        let mut file = fixture();
        put32(&mut file, 0x484, 0x8000_002a);
        put32(&mut file, 0x80 + 24 + 100 + 12 * 8, 12);
        let mut image = Image::parse(&file).unwrap();
        assert_eq!(
            unsafe { restore_imports(image.bytes.as_mut_ptr(), image.imports, library, symbol) },
            1
        );
        assert_eq!(dword(&image.bytes, 0x2080), Some(0x4433_2211));
        assert_eq!(dword(&image.bytes, 0x2084), Some(0x1234_5678));
        assert_eq!(dword(&image.bytes, 0x2088), Some(0));

        put32(&mut file, 0x480, 0x8000_002b);
        let mut image = Image::parse(&file).unwrap();
        assert_eq!(
            unsafe { restore_imports(image.bytes.as_mut_ptr(), image.imports, library, symbol) },
            0
        );
        assert_eq!(dword(&image.bytes, 0x2080), Some(0x8000_002b));
    }

    #[test]
    fn rejects_truncated_sections_and_imports_outside_the_iat() {
        let mut file = fixture();
        assert!(Image::parse(&file[..0x510]).is_err());
        put32(&mut file, 0x410, 0x2090);
        assert!(Image::parse(&file).is_err());
    }

    #[test]
    fn rejects_unsupported_x86_relocations() {
        let mut file = fixture();
        put16(&mut file, 0x508, 0xa003);
        assert!(Image::parse(&file).unwrap().relocate(0x730000).is_err());
    }
}
