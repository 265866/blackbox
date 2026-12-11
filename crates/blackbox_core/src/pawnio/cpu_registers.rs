use crate::pawnio::logical_cpu::LogicalCpu;

/// Read access to the processor's registers, through the `PawnIO` driver in `blackbox_win` and
/// through stand-ins in tests. Every method only reads.
pub trait CpuRegisters {
    /// Reads each of the model-specific registers `msrs` on the logical processor `on`, or on
    /// whichever processor the caller runs on when `on` is `None`, as a package-wide register
    /// can be. Each register gives its value or why it couldn't be read.
    fn read_msrs(
        &mut self,
        on: Option<LogicalCpu>,
        msrs: &[u32],
    ) -> Vec<Result<u64, RegisterError>>;

    /// Reads each of the System Management Network registers at `addresses`, on an AMD
    /// processor, holding the PCI bus mutex other monitoring programs share for the whole batch.
    fn read_smn(&mut self, addresses: &[u32]) -> SmnRead;
}

/// What a batch of SMN reads gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SmnRead {
    /// Another program held the PCI bus mutex past the wait, so nothing was read.
    Busy,
    /// Each register's value or why it couldn't be read, in the order asked for.
    Read(Vec<Result<u32, RegisterError>>),
}

/// Why a register couldn't be read, such as the driver refusing it.
#[must_use]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct RegisterError {
    message: String,
}

impl RegisterError {
    /// An error that says what failed, such as `reading MSR 0x19c on processor 2 failed`.
    pub fn new(message: String) -> Self {
        Self { message }
    }
}
