/// One event log channel the recorder subscribes to, and the `XPath` filter that selects the
/// events it captures there.
///
/// Each channel has a subscription and a bookmark of its own, so a channel the account can't
/// read is left out without losing the others.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureQuery {
    /// The channel's path, such as `System`.
    pub channel: &'static str,
    /// The filter, in the subset of `XPath` 1.0 the event log reads.
    pub xpath: &'static str,
}

impl CaptureQuery {
    /// The channels and filters, in the order they are read. Every provider and ID listed here
    /// has a kind in [`EventKind`](crate::incidents::EventKind).
    ///
    /// The Kernel Plug and Play channel and provider are written in lowercase, which the event
    /// log matches without regard to case.
    pub const ALL: [Self; 3] = [
        Self {
            channel: "System",
            xpath: "*[System[(Provider[@Name='Microsoft-Windows-WHEA-Logger']) or \
                    (Provider[@Name='Microsoft-Windows-Kernel-Power'] and \
                    (EventID=41 or EventID=86 or EventID=109)) or \
                    (Provider[@Name='EventLog'] and \
                    (EventID=6005 or EventID=6006 or EventID=6008)) or \
                    (Provider[@Name='Microsoft-Windows-Kernel-General'] and \
                    (EventID=12 or EventID=13)) or \
                    (Provider[@Name='Microsoft-Windows-Kernel-Boot'] and EventID=20) or \
                    (Provider[@Name='Microsoft-Windows-WER-SystemErrorReporting'] and \
                    EventID=1001) or \
                    (Provider[@Name='volmgr'] and (EventID=46 or EventID=161 or EventID=162)) or \
                    (Provider[@Name='Display'] and EventID=4101) or \
                    (Provider[@Name='nvlddmkm']) or \
                    (Provider[@Name='disk'] and (EventID=7 or EventID=51 or EventID=153)) or \
                    (Provider[@Name='stornvme' or @Name='storahci' or @Name='storport'] and \
                    (EventID=11 or EventID=129)) or \
                    (Provider[@Name='Microsoft-Windows-Ntfs' or @Name='Ntfs'] and \
                    (EventID=55 or EventID=98 or EventID=140)) or \
                    (Provider[@Name='Microsoft-Windows-Resource-Exhaustion-Detector'] and \
                    EventID=2004)]]",
        },
        Self {
            channel: "Application",
            xpath: "*[(System[(Provider[@Name='Application Error'] and EventID=1000) or \
                    (Provider[@Name='Application Hang'] and EventID=1002)]) or \
                    (System[Provider[@Name='Windows Error Reporting'] and EventID=1001] and \
                    EventData[Data[@Name='EventName']='LiveKernelEvent' or \
                    Data[@Name='EventName']='BlueScreen'])]",
        },
        Self {
            channel: "microsoft-windows-kernel-pnp/device management",
            xpath: "*[System[Provider[@Name='microsoft-windows-kernel-pnp'] and \
                    (EventID=1010 or EventID=1011)]]",
        },
    ];
}
