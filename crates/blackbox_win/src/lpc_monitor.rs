use std::thread;
use std::time::Duration;

use blackbox_core::superio::{Chip, Family};

use crate::bus_mutex::BusGuard;
use crate::pawnio_module::{LPC_IO, PawnioModule};
use crate::win_error::WinError;

/// One signed module per configuration port. Its allowed addresses are reset by
/// `ioctl_select_slot`, so two chips cannot share a handle.
#[derive(Debug)]
pub(crate) struct LpcMonitor {
    module: PawnioModule,
    base: u16,
    chip: Chip,
    id: u16,
}

/// Only this module can assemble an LPC call. The worker accepts lane requests, never
/// addresses, register data, module names or port operations.
#[derive(Debug)]
pub(crate) struct LpcRequest {
    name: &'static str,
    buffer: [u8; 48],
    length: usize,
    output_bytes: u32,
}

impl LpcRequest {
    fn new<const N: usize>(name: &'static str, arguments: [u16; N], output_bytes: u32) -> Self {
        let mut buffer = [0; 48];
        buffer[..name.len()].copy_from_slice(name.as_bytes());
        for (cell, argument) in buffer[32..]
            .as_chunks_mut::<8>()
            .0
            .iter_mut()
            .zip(arguments)
        {
            cell.copy_from_slice(&u64::from(argument).to_le_bytes());
        }
        Self {
            name,
            buffer,
            length: 32 + N * 8,
            output_bytes,
        }
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        &self.buffer[..self.length]
    }

    pub(crate) fn name(&self) -> &'static str {
        self.name
    }

    pub(crate) fn output_bytes(&self) -> u32 {
        self.output_bytes
    }
}

pub(crate) trait ConfigurationPort {
    fn lpc(&self, request: &LpcRequest) -> Result<u16, WinError>;
}

fn select(module: &impl ConfigurationPort, port: u16, value: u8) -> Result<(), WinError> {
    module.lpc(&LpcRequest::new(
        "ioctl_pio_outb",
        [port, u16::from(value)],
        0,
    ))?;
    Ok(())
}

fn input(module: &PawnioModule, port: u16) -> Result<u8, WinError> {
    let value = module.lpc(&LpcRequest::new("ioctl_pio_inb", [port], 8))?;
    u8::try_from(value).map_err(|_| WinError::from_code("ioctl_pio_inb", 13))
}

fn config_word(module: &impl ConfigurationPort, index: u16) -> Result<u16, WinError> {
    module.lpc(&LpcRequest::new("ioctl_superio_inw", [index], 8))
}

fn config_byte(module: &PawnioModule, index: u16) -> Result<u16, WinError> {
    module.lpc(&LpcRequest::new("ioctl_superio_inb", [index], 8))
}

fn select_device(module: &PawnioModule, device: u16) -> Result<(), WinError> {
    module.lpc(&LpcRequest::new("ioctl_superio_outb", [7, device], 0))?;
    Ok(())
}

fn identify(module: &impl ConfigurationPort, port: u16) -> Result<Option<u16>, WinError> {
    select(module, port, 0x87)?;
    select(module, port, 0x87)?;
    let id = config_word(module, 0x20);
    if let Ok(id) = id
        && Chip::identify(id).is_some_and(|chip| chip.family() == Family::Nuvoton)
    {
        return Ok(Some(id));
    }
    select(module, port, 0xaa)?;
    if !matches!(id?, 0 | 0xffff) {
        return Ok(None);
    }
    for byte in [0x87, 1, 0x55, if port == 0x2e { 0x55 } else { 0xaa }] {
        select(module, port, byte)?;
    }
    let id = config_word(module, 0x20)?;
    if matches!(id, 0 | 0xffff) {
        return Ok(None);
    }
    if Chip::identify(id).is_some_and(|chip| chip.family() == Family::Ite) {
        return Ok(Some(id));
    }
    exit_configuration(module, port, Family::Ite)?;
    Ok(None)
}

fn exit_configuration(
    module: &impl ConfigurationPort,
    port: u16,
    family: Family,
) -> Result<(), WinError> {
    match family {
        Family::Nuvoton => select(module, port, 0xaa),
        Family::Ite if port == 0x2e => {
            module.lpc(&LpcRequest::new("ioctl_superio_outb", [2, 2], 0))?;
            Ok(())
        }
        Family::Ite => Ok(()),
    }
}

fn valid_base(address: u16, verify: u16) -> bool {
    address == verify && address >= 0x100 && address & 0xf007 == 0 && address != 0xcf8
}

/// Read the enabled hardware monitor's address twice, without enabling a disabled
/// logical device or clearing a firmware I/O lock.
fn monitor_base(module: &PawnioModule, family: Family) -> Result<Option<u16>, WinError> {
    let previous = config_byte(module, 7)?;
    let selected = match family {
        Family::Ite => 4,
        Family::Nuvoton => 0x0b,
    };
    let result = (|| {
        module.lpc(&LpcRequest::new("ioctl_find_bars", [], 0))?;
        select_device(module, selected)?;
        if config_byte(module, 7)? != selected || config_byte(module, 0x30)? & 1 == 0 {
            return Ok(None);
        }
        let base = config_word(module, 0x60)?;
        thread::sleep(Duration::from_millis(1));
        Ok(valid_base(base, config_word(module, 0x60)?).then_some(base))
    })();
    select_device(module, previous)?;
    result
}

impl LpcMonitor {
    /// Some secondary ITE chips are already in configuration mode. Switching modes
    /// again can hang the board. See the IT8792 note in the it87 driver's `it87_find`.
    pub(crate) fn probe(slot: u8, guard: &BusGuard<'_>) -> Result<Option<Self>, WinError> {
        let port = match slot {
            0 => 0x2e,
            1 => 0x4e,
            _ => return Ok(None),
        };
        let module = PawnioModule::load(LPC_IO)?;
        module.lpc(&LpcRequest::new("ioctl_select_slot", [u16::from(slot)], 0))?;
        let before = config_word(&module, 0x20)?;
        let already_open = Chip::identify(before).is_some_and(|chip| chip.family() == Family::Ite);
        let id = if already_open {
            before
        } else if port == 0x4e && before != 0xffff {
            return Ok(None);
        } else if let Some(id) = identify(&module, port)? {
            id
        } else {
            return Ok(None);
        };
        let Some(chip) = Chip::identify(id) else {
            return Ok(None);
        };
        let address = monitor_base(&module, chip.family());
        if !already_open {
            exit_configuration(&module, port, chip.family())?;
        }
        let Some(base) = address? else {
            return Ok(None);
        };
        let monitor = Self {
            module,
            base,
            chip,
            id,
        };
        Ok(monitor.present(guard).then_some(monitor))
    }

    pub(crate) fn chip(&self) -> Chip {
        self.chip
    }

    pub(crate) fn base(&self) -> u16 {
        self.base
    }

    pub(crate) fn id(&self) -> u16 {
        self.id
    }

    pub(crate) fn present(&self, guard: &BusGuard<'_>) -> bool {
        match self.chip.family() {
            Family::Ite => matches!(self.read(0x58, guard), Some(0x90 | 0x7f)),
            Family::Nuvoton => {
                self.read(0x804f, guard) == Some(0x5c) && self.read(0x004f, guard) == Some(0xa3)
            }
        }
    }

    /// Only the address latch and Nuvoton bank selector are writable here. Restore the
    /// original bank even on a failed read, before another monitor can acquire the bus.
    pub(crate) fn read(&self, register: u16, _guard: &BusGuard<'_>) -> Option<u8> {
        let address = self.base + 5;
        let data = self.base + 6;
        let [bank, index] = register.to_be_bytes();
        let read = |index| {
            select(&self.module, address, index).ok()?;
            input(&self.module, data).ok()
        };
        match self.chip.family() {
            Family::Ite => {
                if bank != 0 {
                    return None;
                }
                let value = read(index)?;
                if self.id != 0x8688 && input(&self.module, address).ok()? != index {
                    return None;
                }
                Some(value)
            }
            Family::Nuvoton => banked_read(bank, index, read, |value| {
                select(&self.module, address, 0x4e).ok()?;
                select(&self.module, data, value).ok()
            }),
        }
    }
}

fn banked_read(
    bank: u8,
    index: u8,
    read: impl Fn(u8) -> Option<u8>,
    mut select_bank: impl FnMut(u8) -> Option<()>,
) -> Option<u8> {
    let prior = read(0x4e)?;
    if prior == 0xff {
        return None;
    }
    if prior == bank {
        return read(index);
    }
    select_bank(bank)?;
    let value = read(index);
    select_bank(prior)?;
    value
}

#[cfg(test)]
mod tests {
    use super::{ConfigurationPort, LpcRequest};
    use crate::win_error::WinError;

    struct EmptyPort(u16);

    impl ConfigurationPort for EmptyPort {
        fn lpc(&self, request: &LpcRequest) -> Result<u16, WinError> {
            match request.name() {
                "ioctl_superio_inw" => Ok(self.0),
                "ioctl_pio_outb" if request.bytes()[32..34] == [0x2e, 0] => Ok(0),
                other => panic!("unexpected operation on an unresponsive slot: {other}"),
            }
        }
    }

    #[test]
    fn a_slot_without_a_chip_id_never_receives_a_data_write() {
        for id in [0, 0xffff] {
            assert_eq!(super::identify(&EmptyPort(id), 0x2e).unwrap(), None);
        }
    }

    #[test]
    fn a_failed_read_restores_the_nuvoton_bank_but_a_floating_bus_gets_no_writes() {
        for prior in [None, Some(0xff), Some(4), Some(0x80)] {
            let mut banks = Vec::new();
            let value = super::banked_read(
                4,
                0x90,
                |index| if index == 0x4e { prior } else { None },
                |bank| {
                    banks.push(bank);
                    Some(())
                },
            );
            assert_eq!(value, None);
            if prior == Some(0x80) {
                assert_eq!(banks, [4, 0x80]);
            } else {
                assert!(banks.is_empty(), "{prior:?}");
            }
        }
    }

    #[test]
    fn only_a_stable_aligned_monitor_address_is_usable() {
        for base in [0x290, 0xa40, 0xa60] {
            assert!(super::valid_base(base, base));
            assert!(!super::valid_base(base, base + 8));
        }
        for base in [0, 0x2e, 0x4e, 0x291, 0xcf8, 0x1000, 0xffff] {
            assert!(!super::valid_base(base, base));
        }
    }

    #[test]
    fn signed_module_inputs_are_padded_and_only_include_the_requested_cells() {
        let select = LpcRequest::new("ioctl_pio_outb", [0x295, 0x4e], 0);
        assert_eq!(select.bytes().len(), 48);
        assert_eq!(&select.bytes()[..14], b"ioctl_pio_outb");
        assert!(select.bytes()[14..32].iter().all(|byte| *byte == 0));
        assert_eq!(&select.bytes()[32..40], &0x295_u64.to_le_bytes());
        assert_eq!(&select.bytes()[40..], &0x4e_u64.to_le_bytes());
        assert_eq!(select.output_bytes(), 0);
        assert_eq!(
            LpcRequest::new("ioctl_pio_inb", [0x296], 8).bytes().len(),
            40
        );
        assert_eq!(LpcRequest::new("ioctl_find_bars", [], 0).bytes().len(), 32);
    }
}
