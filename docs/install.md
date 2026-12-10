# Install blackbox

Read this page to put blackbox on your machine and start its service. It shows how to install a
release or build from source, how to set up and remove the service, and how to update.

blackbox runs on Windows 10 and 11 on x86-64. It needs no driver. Its service needs an
administrator to install it.

Each [release](https://github.com/265866/blackbox/releases) has one archive per
platform:

- Windows on x86-64: `blackbox-<version>-x86_64-pc-windows-msvc.zip`

## Install a release

1. Download the archive for your platform and `SHA256SUMS` from the release.
2. Check the download as [Verify a release](verifying-releases.md) shows.
3. Unpack the archive and move `blackbox.exe` to a directory it can stay in, such as
   `C:\Program Files\blackbox`, and add that directory to your `PATH`. The service runs the file
   from where it was when you installed the service, so don't move it afterwards. The
   archive's `README.md` opens with a line that links to the repository at the release's tag,
   where its links and images work.

## Build from source

You need [Rust](https://rustup.rs/) and the
[Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) with the
"Desktop development with C++" workload.

```powershell
cargo install --locked --git https://github.com/265866/blackbox blackbox
```

## Start the service

1. Open Terminal with **Run as administrator**.
2. Run:

   ```powershell
   blackbox install
   ```

   It creates `%ProgramData%\blackbox`, writable only by SYSTEM and Administrators, registers
   the `blackbox` service to start with Windows, and starts it.

3. Check it from any prompt:

   ```powershell
   blackbox status
   ```

From a prompt that isn't elevated, `blackbox install` stops with an error that asks for an
elevated prompt; it doesn't ask Windows to elevate it.

## Update

1. From an elevated prompt, run `blackbox uninstall`. The ring stays.
2. Replace `blackbox.exe` with the new release, at the same path.
3. Run `blackbox install` again.

A release that changes the ring's format says so in [CHANGELOG.md](../CHANGELOG.md). The new
version then refuses the old `ring.bin` with an error that names it; move it away to keep it, or
delete it.

## Remove

1. From an elevated prompt, run `blackbox uninstall`.
2. Delete `%ProgramData%\blackbox` and `blackbox.exe`.
