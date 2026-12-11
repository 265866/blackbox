/// The bytes before the structure table in what `GetSystemFirmwareTable('RSMB')` returns: the
/// calling method, the SMBIOS major and minor version, the DMI revision and the table's length.
const RAW_HEADER_LEN: usize = 8;

/// SMBIOS structure type 17, Memory Device.
const MEMORY_DEVICE: u8 = 17;

/// SMBIOS structure type 127, End-of-Table.
const END_OF_TABLE: u8 = 127;

/// One installed memory module, from its SMBIOS Memory Device (type 17) structure, as DMTF's
/// SMBIOS specification (DSP0134) lays it out. The serial number is left out, since it
/// identifies the part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryModule {
    /// Where the module sits, such as `ChannelA-DIMM1`.
    pub locator: String,
    /// Its maker, as the module's SPD says.
    pub manufacturer: Option<String>,
    /// Its part number, such as `F4-3600C18-32GVK`.
    pub part_number: Option<String>,
    /// Its size in MiB.
    pub size_mib: Option<u64>,
    /// The fastest speed it is rated for, in megatransfers per second.
    pub rated_mts: Option<u32>,
    /// The speed the firmware set it to, in megatransfers per second.
    pub configured_mts: Option<u32>,
}

impl MemoryModule {
    /// Every installed module in `raw`, the SMBIOS table as `GetSystemFirmwareTable('RSMB')`
    /// returns it. An empty slot, whose size is 0, is left out, and so is a structure cut short.
    #[must_use]
    pub fn parse_smbios(raw: &[u8]) -> Vec<Self> {
        let Some(declared) = raw
            .get(4..8)
            .and_then(|bytes| bytes.try_into().ok())
            .map(u32::from_le_bytes)
        else {
            return Vec::new();
        };
        let end = usize::try_from(declared)
            .unwrap_or(usize::MAX)
            .saturating_add(RAW_HEADER_LEN)
            .min(raw.len());
        let table = raw.get(RAW_HEADER_LEN..end).unwrap_or(&[]);
        let mut modules = Vec::new();
        let mut offset = 0;
        while let Some(structure) = Structure::at(table, offset) {
            if structure.kind == END_OF_TABLE {
                break;
            }
            if structure.kind == MEMORY_DEVICE
                && let Some(module) = Self::from_structure(&structure)
            {
                modules.push(module);
            }
            offset = structure.next;
        }
        modules
    }

    fn from_structure(structure: &Structure<'_>) -> Option<Self> {
        let size = structure.word(0x0c)?;
        if size == 0 {
            return None;
        }
        let size_mib = match size {
            0xffff => None,
            0x7fff => structure
                .dword(0x1c)
                .map(|mib| u64::from(mib & 0x7fff_ffff)),
            size if size & 0x8000 != 0 => Some(u64::from(size & 0x7fff) / 1024),
            size => Some(u64::from(size)),
        };
        Some(Self {
            locator: structure
                .string(0x10)
                .unwrap_or_else(|| format!("handle {:#06x}", structure.handle)),
            manufacturer: structure.string(0x17),
            part_number: structure.string(0x1a),
            size_mib,
            rated_mts: structure.speed(0x15, 0x54),
            configured_mts: structure.speed(0x20, 0x58),
        })
    }
}

/// One SMBIOS structure: its formatted area and the strings after it.
#[derive(Debug)]
struct Structure<'table> {
    kind: u8,
    handle: u16,
    formatted: &'table [u8],
    strings: Vec<&'table [u8]>,
    next: usize,
}

impl<'table> Structure<'table> {
    /// The structure at `offset` in `table`, or `None` past the end or when it is cut short.
    fn at(table: &'table [u8], offset: usize) -> Option<Self> {
        let header = table.get(offset..offset.checked_add(4)?)?;
        let length = usize::from(header[1]);
        if length < 4 {
            return None;
        }
        let formatted = table.get(offset..offset.checked_add(length)?)?;
        let mut strings = Vec::new();
        let mut cursor = offset + length;
        loop {
            let rest = table.get(cursor..)?;
            let len = rest.iter().position(|&byte| byte == 0)?;
            if len == 0 {
                cursor += if strings.is_empty() { 2 } else { 1 };
                break;
            }
            strings.push(&rest[..len]);
            cursor += len + 1;
        }
        Some(Self {
            kind: header[0],
            handle: u16::from_le_bytes([header[2], header[3]]),
            formatted,
            strings,
            next: cursor,
        })
    }

    fn word(&self, at: usize) -> Option<u16> {
        let bytes = self.formatted.get(at..at + 2)?;
        Some(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    fn dword(&self, at: usize) -> Option<u32> {
        let bytes = self.formatted.get(at..at + 4)?;
        Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    /// The string the byte at `at` numbers, trimmed, or `None` for string 0 or a blank one.
    fn string(&self, at: usize) -> Option<String> {
        let index = usize::from(*self.formatted.get(at)?);
        let bytes = self.strings.get(index.checked_sub(1)?)?;
        let text = String::from_utf8_lossy(bytes).trim().to_owned();
        (!text.is_empty()).then_some(text)
    }

    /// A speed word at `at`, which `0xFFFF` defers to the double word at `extended`; 0 is
    /// unknown.
    fn speed(&self, at: usize, extended: usize) -> Option<u32> {
        match self.word(at)? {
            0 => None,
            0xffff => self.dword(extended).filter(|&speed| speed != 0),
            speed => Some(u32::from(speed)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::MemoryModule;

    /// A type 17 structure of SMBIOS 3.2's length, 0x54 bytes, for a module of `size_mib` MiB in
    /// `locator`, whose size goes in the extended size field from 32 GiB, as the spec says, and
    /// with made-up maker and part number strings.
    fn memory_device(size_mib: u32, rated: u16, configured: u16, locator: &str) -> Vec<u8> {
        let mut formatted = vec![0_u8; 0x54];
        formatted[0] = 17;
        formatted[1] = 0x54;
        formatted[2..4].copy_from_slice(&0x0040_u16.to_le_bytes());
        let size = u16::try_from(size_mib).unwrap_or(0x7fff).min(0x7fff);
        formatted[0x0c..0x0e].copy_from_slice(&size.to_le_bytes());
        formatted[0x1c..0x20].copy_from_slice(&size_mib.to_le_bytes());
        formatted[0x10] = 1;
        formatted[0x15..0x17].copy_from_slice(&rated.to_le_bytes());
        formatted[0x17] = 2;
        formatted[0x18] = 3;
        formatted[0x1a] = 4;
        formatted[0x20..0x22].copy_from_slice(&configured.to_le_bytes());
        for text in [locator, "Example Maker", "SERIAL-NOT-KEPT", "EX-3600-32G"] {
            formatted.extend_from_slice(text.as_bytes());
            formatted.push(0);
        }
        formatted.push(0);
        formatted
    }

    fn raw_table(structures: &[Vec<u8>]) -> Vec<u8> {
        let mut table: Vec<u8> = structures.concat();
        table.extend_from_slice(&[127, 4, 0xff, 0xff, 0, 0]);
        let mut raw = vec![0, 3, 2, 0];
        raw.extend_from_slice(&u32::try_from(table.len()).expect("small").to_le_bytes());
        raw.extend_from_slice(&table);
        raw
    }

    #[test]
    fn installed_modules_are_read_and_empty_slots_left_out() {
        let empty_slot = memory_device(0, 0, 0, "ChannelA-DIMM0");
        let raw = raw_table(&[
            vec![0, 4, 0, 0, b'x', 0, 0],
            memory_device(32_768, 3600, 2666, "ChannelA-DIMM1"),
            empty_slot,
        ]);
        let modules = MemoryModule::parse_smbios(&raw);
        assert_eq!(
            modules,
            [MemoryModule {
                locator: "ChannelA-DIMM1".to_owned(),
                manufacturer: Some("Example Maker".to_owned()),
                part_number: Some("EX-3600-32G".to_owned()),
                size_mib: Some(32_768),
                rated_mts: Some(3600),
                configured_mts: Some(2666),
            }],
            "the BIOS structure and the empty slot are skipped"
        );
    }

    #[test]
    fn a_table_cut_short_reads_what_is_whole() {
        let mut raw = raw_table(&[memory_device(16_384, 3200, 3200, "DIMM_B1")]);
        raw.truncate(40);
        assert!(
            MemoryModule::parse_smbios(&raw).is_empty(),
            "a structure without its strings is left out, not guessed"
        );
        assert!(MemoryModule::parse_smbios(&[]).is_empty(), "no table");
    }
}
