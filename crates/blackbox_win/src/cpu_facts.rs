use std::arch::x86_64;
use std::ptr;

use blackbox_core::decode::CpuSignature;
use blackbox_core::pawnio::{CpuFacts, LogicalCpu};
use windows_sys::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
use windows_sys::Win32::System::SystemInformation::{
    GetLogicalProcessorInformationEx, RelationProcessorCore,
};

use crate::win_error::WinError;

/// The processor's vendor, signature and brand from `CPUID`, and the first logical processor
/// of each core from `GetLogicalProcessorInformationEx`.
///
/// # Errors
///
/// Returns the error of `GetLogicalProcessorInformationEx`, or of reading what it returned.
pub(crate) fn cpu_facts() -> Result<CpuFacts, WinError> {
    let leaf_0 = x86_64::__cpuid(0);
    let mut vendor = [0; 12];
    vendor[..4].copy_from_slice(&leaf_0.ebx.to_le_bytes());
    vendor[4..8].copy_from_slice(&leaf_0.edx.to_le_bytes());
    vendor[8..].copy_from_slice(&leaf_0.ecx.to_le_bytes());
    let signature = CpuSignature::new(x86_64::__cpuid(1).eax);
    let mut brand = Vec::with_capacity(48);
    if x86_64::__cpuid(0x8000_0000).eax >= 0x8000_0004 {
        for leaf in 0x8000_0002_u32..=0x8000_0004 {
            let result = x86_64::__cpuid(leaf);
            for register in [result.eax, result.ebx, result.ecx, result.edx] {
                brand.extend_from_slice(&register.to_le_bytes());
            }
        }
    }
    let end = brand
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(brand.len());
    let brand = String::from_utf8_lossy(&brand[..end]).trim().to_owned();
    let info = processor_cores()?;
    let cores = LogicalCpu::first_of_each_core(&info)
        .map_err(|_| WinError::from_code("GetLogicalProcessorInformationEx", 0))?;
    Ok(CpuFacts {
        vendor: CpuFacts::vendor_of(&vendor),
        signature,
        brand,
        cores,
    })
}

/// The buffer `GetLogicalProcessorInformationEx(RelationProcessorCore)` fills.
#[expect(
    unsafe_code,
    reason = "GetLogicalProcessorInformationEx is a Win32 call"
)]
fn processor_cores() -> Result<Vec<u8>, WinError> {
    let mut len = 0_u32;
    // SAFETY: A null buffer with a length of 0 asks for the length needed, which the call
    // writes to `len`.
    let sized = unsafe {
        GetLogicalProcessorInformationEx(RelationProcessorCore, ptr::null_mut(), &raw mut len)
    };
    let error = WinError::last("GetLogicalProcessorInformationEx");
    if sized != 0 || error.code() != ERROR_INSUFFICIENT_BUFFER {
        return Err(error);
    }
    let mut buffer = vec![0_u8; usize::try_from(len).unwrap_or(0)];
    // SAFETY: The buffer holds `len` writable bytes, and the call writes at most that many,
    // setting `len` to what it wrote. The entries are read as bytes, so the buffer's alignment
    // doesn't matter.
    let filled = unsafe {
        GetLogicalProcessorInformationEx(
            RelationProcessorCore,
            buffer.as_mut_ptr().cast(),
            &raw mut len,
        )
    };
    if filled == 0 {
        return Err(WinError::last("GetLogicalProcessorInformationEx"));
    }
    buffer.truncate(usize::try_from(len).unwrap_or(0));
    Ok(buffer)
}
