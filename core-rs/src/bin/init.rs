// SPDX-License-Identifier: GPL-3.0-or-later

use std::ffi::CString;
use std::fmt;
use std::fs;
use std::io::{self, Read, Write};
use std::os::fd::RawFd;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[path = "../coldplug.rs"]
mod coldplug;

const NEWROOT: &str = "/newroot";
const RUNTIME: &str = "/run/tinyalpine";
const BOOTED_MARKER: &str = "/run/tinyalpine/booted";
// Second marker written into the composed (overlay) root. Unlike the /run
// marker it survives the root move and lets stage 2 be detected even if /run
// is reset, provided the overlay root itself is mounted.
const ROOT_BOOTED_MARKER: &str = "/etc/tinyalpine/.booted";
const STAGE2_INIT: &str = "/etc/tinyalpine/rc.init";

const LOOP_SET_FD: libc::c_ulong = 0x4C00;
const LOOP_CTL_GET_FREE: libc::c_ulong = 0x4C82;

const ZRAM_MAX_BYTES: u64 = 512 * 1024 * 1024;
const ZRAM_MIN_BYTES: u64 = 16 * 1024 * 1024;
// swapon flags: SWAP_FLAG_PREFER (0x8000) | priority 100, so zram wins over
// any disk swap when several swap areas are active.
const SWAP_PRIORITY: libc::c_int = 0x8000 | 100;

/// Best-effort log sink for PID 1. Stdout/stderr are inherited from the
/// kernel's `/dev/console`, which is the *preferred* console: with
/// `console=tty0 console=ttyS0,115200` on a laptop without a real UART that
/// resolves to ttyS0 and every write returns EIO. Rust's `println!`/`eprintln!`
/// panic on write errors, so init must never use them; write directly to
/// `/dev/tty0` (visible screen before/without printk) and `/dev/kmsg` (kernel
/// log/console) and ignore failures. Never hold a global lock here: this is
/// called from the panic hook too.
fn log_to(path: &str, bytes: &[u8]) {
    if let Ok(mut file) = fs::OpenOptions::new().write(true).open(path) {
        let _ = file.write_all(bytes);
    }
}

/// The last `console=` token on the kernel command line is the preferred
/// console backing `/dev/console`.
fn preferred_console(cmdline: &str) -> Option<&str> {
    cmdline
        .split_whitespace()
        .filter_map(|arg| arg.strip_prefix("console="))
        .last()
}

fn klog(level: char, msg: &str) {
    // Direct tty0 copy first: it is visible even if the kernel console path is
    // blocked writing to a dead preferred serial console.
    let plain = format!("tinyalpine-init: {msg}\n");
    log_to("/dev/tty0", plain.as_bytes());
    // Mirror to the preferred console unless that already is tty0 (avoids
    // duplicate lines). With a real serial port `/dev/console` is ttyS0, which
    // keeps the boot markers in serial logs at loglevel=4; on a laptop without
    // UART the write returns EIO and is ignored, never fatal.
    let cmdline = fs::read_to_string("/proc/cmdline").unwrap_or_default();
    let preferred = preferred_console(&cmdline);
    let console_is_tty0 = preferred
        .is_some_and(|name| name == "tty0" || name.starts_with("tty0,"));
    if !console_is_tty0 {
        log_to("/dev/console", plain.as_bytes());
    }
    let line = format!("<{}>tinyalpine-init: {}\n", level, msg);
    log_to("/dev/kmsg", line.as_bytes());
}

fn init_step(step: &str) {
    info(&format!("[INIT-STEP] {step}"));
}

fn info(msg: &str) {
    klog('6', msg);
}

fn warn(msg: &str) {
    klog('4', msg);
}

fn error(msg: &str) {
    klog('3', msg);
}

#[derive(Debug)]
struct InitError {
    ctx: String,
    err: io::Error,
}

impl InitError {
    fn new(ctx: impl Into<String>, err: io::Error) -> Self {
        Self {
            ctx: ctx.into(),
            err,
        }
    }
}

impl fmt::Display for InitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.ctx, self.err)
    }
}

impl std::error::Error for InitError {}

trait Ctx<T> {
    fn ctx(self, ctx: &str) -> Result<T, InitError>;
}

impl<T> Ctx<T> for io::Result<T> {
    fn ctx(self, ctx: &str) -> Result<T, InitError> {
        self.map_err(|e| InitError::new(ctx, e))
    }
}

struct Fd(RawFd);

impl Fd {
    fn raw(&self) -> RawFd {
        self.0
    }
}

impl Drop for Fd {
    fn drop(&mut self) {
        unsafe {
            libc::close(self.0);
        }
    }
}

fn cstr(s: &str) -> io::Result<CString> {
    CString::new(s).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "interior NUL byte"))
}

fn cpath(p: &Path) -> io::Result<CString> {
    CString::new(p.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "interior NUL byte"))
}

fn open_c(path: &Path, flags: libc::c_int) -> io::Result<Fd> {
    let c = cpath(path)?;
    let fd = unsafe { libc::open(c.as_ptr(), flags) };
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(Fd(fd))
    }
}

fn mount_fs(
    source: Option<&str>,
    target: &Path,
    fstype: Option<&str>,
    flags: libc::c_ulong,
    data: Option<&str>,
) -> io::Result<()> {
    let src = match source {
        Some(s) => Some(cstr(s)?),
        None => None,
    };
    let fst = match fstype {
        Some(s) => Some(cstr(s)?),
        None => None,
    };
    let dat = match data {
        Some(s) => Some(cstr(s)?),
        None => None,
    };
    let tgt = cpath(target)?;
    let rc = unsafe {
        libc::mount(
            src.as_ref().map_or(ptr::null(), |c| c.as_ptr()),
            tgt.as_ptr(),
            fst.as_ref().map_or(ptr::null(), |c| c.as_ptr()),
            flags,
            dat.as_ref()
                .map_or(ptr::null(), |c| c.as_ptr() as *const libc::c_void),
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn mount_or_busy(
    source: &str,
    target: &str,
    fstype: &str,
    flags: libc::c_ulong,
    data: &str,
) -> io::Result<()> {
    match mount_fs(Some(source), Path::new(target), Some(fstype), flags, Some(data)) {
        Ok(()) => Ok(()),
        Err(e) if e.raw_os_error() == Some(libc::EBUSY) => Ok(()),
        Err(e) => Err(e),
    }
}

fn chdir(path: &Path) -> io::Result<()> {
    let c = cpath(path)?;
    if unsafe { libc::chdir(c.as_ptr()) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn early_mounts() -> io::Result<()> {
    for dir in ["/dev", "/proc", "/sys", "/run", "/tmp"] {
        fs::create_dir_all(dir)?;
    }
    mount_or_busy("devtmpfs", "/dev", "devtmpfs", libc::MS_NOSUID, "mode=0755")?;
    mount_or_busy(
        "proc",
        "/proc",
        "proc",
        libc::MS_NOSUID | libc::MS_NOEXEC | libc::MS_NODEV,
        "",
    )?;
    mount_or_busy(
        "sysfs",
        "/sys",
        "sysfs",
        libc::MS_NOSUID | libc::MS_NOEXEC | libc::MS_NODEV,
        "",
    )?;
    mount_or_busy(
        "tmpfs",
        "/run",
        "tmpfs",
        libc::MS_NOSUID | libc::MS_NODEV,
        "mode=0755",
    )?;
    mount_or_busy(
        "tmpfs",
        "/tmp",
        "tmpfs",
        libc::MS_NOSUID | libc::MS_NODEV,
        "mode=1777",
    )?;
    Ok(())
}

fn parse_meminfo(text: &str, key: &str) -> io::Result<u64> {
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix(key) {
            let value = rest
                .split_whitespace()
                .next()
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing meminfo value"))?;
            return value.parse::<u64>().map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, "invalid meminfo value")
            });
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!("missing meminfo key {key}"),
    ))
}

fn mem_total_kb() -> io::Result<u64> {
    let text = fs::read_to_string("/proc/meminfo")?;
    parse_meminfo(&text, "MemTotal:")
}

fn page_size() -> u64 {
    let value = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if value > 0 {
        value as u64
    } else {
        4096
    }
}

fn choose_zram_size(total_kb: u64, page: u64) -> u64 {
    let page = if page == 0 { 4096 } else { page };
    // Small guests (in practice the 48-64 MB certification ladder) cannot
    // survive on half of RAM during boot: give them all of it. Mid-size
    // guests get half; everything is capped at ZRAM_MAX_BYTES and it is
    // compressed swap, so the reservation costs little real memory.
    let small = total_kb < 128 * 1024;
    let asked = if small {
        total_kb.saturating_mul(1024)
    } else {
        total_kb.saturating_mul(1024) / 2
    };
    let size = asked.min(ZRAM_MAX_BYTES).max(ZRAM_MIN_BYTES);
    let aligned = (size / page) * page;
    if aligned < page {
        page
    } else {
        aligned
    }
}

fn wait_for_path(path: &str, attempts: u32, millis: u64) -> io::Result<()> {
    for _ in 0..attempts {
        if Path::new(path).exists() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(millis));
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!("{path} did not appear"),
    ))
}

fn create_zram_device() -> io::Result<String> {
    // Prefer zram0 (the default device) so the swap device matches the usual
    // tooling output (zramctl, /proc/swaps) and no hot_add is needed.
    if Path::new("/dev/zram0").exists()
        && fs::read_to_string("/sys/block/zram0/disksize")
            .map(|s| s.trim() == "0")
            .unwrap_or(true)
    {
        return Ok("/dev/zram0".to_string());
    }
    let control = Path::new("/sys/class/zram-control/hot_add");
    if control.exists() {
        let id = fs::read_to_string(control)?.trim().to_string();
        if !id.is_empty() {
            let dev = format!("/dev/zram{id}");
            wait_for_path(&dev, 100, 20)?;
            return Ok(dev);
        }
    }
    if Path::new("/dev/zram0").exists() {
        return Ok("/dev/zram0".to_string());
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "no zram device available",
    ))
}

fn random_uuid() -> [u8; 16] {
    let mut uuid = [0u8; 16];
    if let Ok(mut file) = fs::File::open("/dev/urandom") {
        let _ = file.read_exact(&mut uuid);
    } else {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        uuid[0..8].copy_from_slice(&now.as_secs().to_le_bytes());
        uuid[8..12].copy_from_slice(&now.subsec_nanos().to_le_bytes());
        uuid[12..16].copy_from_slice(&(unsafe { libc::getpid() } as i32).to_le_bytes());
    }
    uuid
}

fn build_swap_header(page: u64, size: u64, uuid: [u8; 16]) -> io::Result<Vec<u8>> {
    if page < 4096 || page % 4096 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unsupported page size for swap header",
        ));
    }
    let pages = size / page;
    if pages < 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "swap area smaller than one page",
        ));
    }
    let mut buf = vec![0u8; page as usize];
    buf[1024..1028].copy_from_slice(&1u32.to_le_bytes());
    buf[1028..1032].copy_from_slice(&((pages - 1) as u32).to_le_bytes());
    buf[1032..1036].copy_from_slice(&0u32.to_le_bytes());
    buf[1036..1052].copy_from_slice(&uuid);
    let magic = b"SWAPSPACE2";
    let offset = buf.len() - magic.len();
    buf[offset..].copy_from_slice(magic);
    Ok(buf)
}

fn write_swap_header(device: &Path, size: u64) -> io::Result<()> {
    let header = build_swap_header(page_size(), size, random_uuid())?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .open(device)?;
    file.write_all(&header)?;
    file.sync_all()
}

fn enable_swap(device: &str) -> io::Result<()> {
    let c = cstr(device)?;
    // Highest swap priority so zram is preferred over any disk swap.
    if unsafe { libc::swapon(c.as_ptr(), SWAP_PRIORITY) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Sysctl tuning for a RAM-tight boot: write each `path value` pair when the
/// sysctl exists, ignoring the ones this kernel does not provide. Each
/// failure is logged; the first one is returned.
fn write_sysctls(pairs: &[(&str, &str)]) -> io::Result<()> {
    let mut first_err = None;
    for (path, value) in pairs {
        let file = Path::new(path);
        if !file.exists() {
            continue;
        }
        if let Err(e) = fs::write(file, format!("{value}\n")) {
            warn(&format!("cannot write {path}={value}: {e}"));
            if first_err.is_none() {
                first_err = Some(io::Error::new(e.kind(), format!("{path}: {e}")));
            }
        }
    }
    match first_err {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// Prefer compressed zram over dropping file cache, and read swap in single
/// pages: on a 32-64 MB guest the boot peak is swap-heavy, and page-cluster=3
/// (8 pages per read) allocates an 8-page contiguous block that fails under
/// fragmentation ("deadlocked on memory"). page-cluster=0 reads one page.
fn tune_memory_pressure() -> io::Result<()> {
    write_sysctls(&[
        ("/proc/sys/vm/swappiness", "100"),
        ("/proc/sys/vm/page-cluster", "0"),
    ])
}

fn zram_total_kb() -> u64 {
    match mem_total_kb() {
        Ok(v) => v,
        Err(e) => {
            warn(&format!("cannot read MemTotal, assuming 512 MiB: {e}"));
            512 * 1024
        }
    }
}

fn setup_zram() -> io::Result<Option<String>> {
    let device = create_zram_device()?;
    let name = Path::new(&device)
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid zram device name"))?
        .to_string();
    let sys = format!("/sys/block/{name}");
    let comp = format!("{sys}/comp_algorithm");
    if Path::new(&comp).exists() {
        match fs::write(&comp, "zstd") {
            Ok(()) => {
                let selected = fs::read_to_string(&comp).unwrap_or_default();
                info(&format!("zram {name} comp_algorithm: {}", selected.trim()));
            }
            Err(e) => warn(&format!("cannot set zram comp_algorithm to zstd: {e}")),
        }
    } else {
        warn("zram comp_algorithm attribute not present");
    }
    let size = choose_zram_size(zram_total_kb(), page_size());
    fs::write(format!("{sys}/disksize"), size.to_string())?;
    write_swap_header(Path::new(&device), size)?;
    enable_swap(&device)?;
    info(&format!("zram swap enabled on {device} ({size} bytes)"));
    Ok(Some(device))
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Cmdline {
    ext: Vec<String>,
    persist: Option<String>,
    persist_fstype: Option<String>,
    init: Option<String>,
    stage: Option<u32>,
    mode: Option<String>,
    /// `tinyalpine.exclude=a,b`: modules blocked before coldplug runs.
    exclude: Vec<String>,
}

/// Boot profile: `tinyalpine.profile=`/`tinyalpine.mode=` on the command line
/// wins, then /etc/tinyalpine/mode in the running root or any mounted
/// extension layer, default `server`.
fn boot_mode(cmd: &Cmdline) -> String {
    if let Some(mode) = &cmd.mode {
        return mode.clone();
    }
    let layers = Path::new(RUNTIME).join("lower");
    let mut roots = vec![PathBuf::from("/")];
    if let Ok(entries) = fs::read_dir(&layers) {
        let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
        paths.sort();
        roots.extend(paths);
    }
    for root in roots {
        if let Ok(text) = fs::read_to_string(root.join("etc/tinyalpine/mode")) {
            let mode = text.trim();
            if !mode.is_empty() {
                return mode.to_string();
            }
        }
    }
    "server".to_string()
}

fn parse_cmdline(text: &str) -> Cmdline {
    let mut cmd = Cmdline::default();
    for token in text.split_whitespace() {
        if let Some(v) = token.strip_prefix("tinyalpine.ext=") {
            if !v.is_empty() {
                cmd.ext.push(v.to_string());
            }
        } else if let Some(v) = token.strip_prefix("tinyalpine.mode=") {
            if !v.is_empty() {
                cmd.mode = Some(v.to_string());
            }
        } else if let Some(v) = token.strip_prefix("tinyalpine.profile=") {
            if !v.is_empty() {
                cmd.mode = Some(v.to_string());
            }
        } else if let Some(v) = token.strip_prefix("tinyalpine.exclude=") {
            for module in v.split(',') {
                let module = module.trim();
                if !module.is_empty() && !cmd.exclude.iter().any(|m| m == module) {
                    cmd.exclude.push(module.to_string());
                }
            }
        } else if let Some(v) = token.strip_prefix("tinyalpine.persist.fstype=") {
            if !v.is_empty() {
                cmd.persist_fstype = Some(v.to_string());
            }
        } else if let Some(v) = token.strip_prefix("tinyalpine.persist=") {
            if !v.is_empty() {
                cmd.persist = Some(v.to_string());
            }
        } else if let Some(v) = token.strip_prefix("tinyalpine.stage=") {
            if let Ok(stage) = v.parse::<u32>() {
                cmd.stage = Some(stage);
            }
        } else if let Some(v) = token.strip_prefix("tinyalpine.init=") {
            if !v.is_empty() {
                cmd.init = Some(v.to_string());
            }
        } else if let Some(v) = token.strip_prefix("init=") {
            if !v.is_empty() && cmd.init.is_none() {
                cmd.init = Some(v.to_string());
            }
        }
    }
    cmd
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Extension {
    name: String,
    path: PathBuf,
}

fn sanitize_name(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('.');
    if trimmed.is_empty() {
        "ext".to_string()
    } else {
        trimmed.to_string()
    }
}

fn derive_name(path: &str) -> String {
    Path::new(path)
        .file_stem()
        .and_then(|s| s.to_str())
        .map(sanitize_name)
        .unwrap_or_else(|| "ext".to_string())
}

fn parse_extension_lines(text: &str) -> Vec<Extension> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let first = match parts.next() {
            Some(v) => v,
            None => continue,
        };
        let (name, path) = match parts.next() {
            Some(p) => (sanitize_name(first), p.to_string()),
            None => (derive_name(first), first.to_string()),
        };
        out.push(Extension {
            name,
            path: PathBuf::from(path),
        });
    }
    out
}

fn load_extensions(cmd: &Cmdline) -> Vec<Extension> {
    if !cmd.ext.is_empty() {
        return cmd
            .ext
            .iter()
            .map(|p| Extension {
                name: derive_name(p),
                path: PathBuf::from(p),
            })
            .collect();
    }
    for candidate in [
        "/etc/tinyalpine/extensions.list",
        "/run/tinyalpine/extensions.list",
    ] {
        if Path::new(candidate).is_file() {
            match fs::read_to_string(candidate) {
                Ok(text) => return parse_extension_lines(&text),
                Err(e) => warn(&format!("cannot read {candidate}: {e}")),
            }
        }
    }
    Vec::new()
}

fn loop_get_free() -> io::Result<i32> {
    let control = Path::new("/dev/loop-control");
    if control.exists() {
        let fd = open_c(control, libc::O_RDWR | libc::O_CLOEXEC)?;
        let number = unsafe { libc::ioctl(fd.raw(), LOOP_CTL_GET_FREE as _) };
        if number >= 0 {
            return Ok(number);
        }
    }
    for number in 0..64 {
        let backing = format!("/sys/block/loop{number}/loop/backing_file");
        let busy = fs::read_to_string(&backing)
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
        if busy {
            continue;
        }
        let dev = format!("/dev/loop{number}");
        if Path::new(&dev).exists() {
            return Ok(number);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "no free loop device",
    ))
}

fn attach_loop(image: &Path) -> io::Result<String> {
    let img = open_c(image, libc::O_RDONLY | libc::O_CLOEXEC)?;
    let number = loop_get_free()?;
    let path = format!("/dev/loop{number}");
    let loop_fd = open_c(Path::new(&path), libc::O_RDWR | libc::O_CLOEXEC)?;
    let rc = unsafe { libc::ioctl(loop_fd.raw(), LOOP_SET_FD as _, img.raw() as libc::c_ulong) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(path)
}

fn prepare_lowers(extensions: &[Extension]) -> io::Result<Vec<String>> {
    let base = Path::new(RUNTIME).join("lower");
    fs::create_dir_all(&base)?;
    let mut mounted = Vec::new();
    for (index, ext) in extensions.iter().enumerate() {
        if !ext.path.exists() {
            warn(&format!("extension image missing: {}", ext.path.display()));
            continue;
        }
        let target = base.join(format!("{:02}-{}", index, ext.name));
        fs::create_dir_all(&target)?;
        init_step(&format!("sqfs {} begin", ext.name));
        match attach_loop(&ext.path) {
            Ok(loopdev) => {
                match mount_fs(
                    Some(loopdev.as_str()),
                    &target,
                    Some("squashfs"),
                    libc::MS_RDONLY | libc::MS_NOSUID | libc::MS_NODEV,
                    None,
                ) {
                    Ok(()) => {
                        info(&format!(
                            "mounted {} on {} via {}",
                            ext.path.display(),
                            target.display(),
                            loopdev
                        ));
                        mounted.push(target.to_string_lossy().into_owned());
                    }
                    Err(e) => warn(&format!(
                        "squashfs mount failed for {}: {e}",
                        ext.path.display()
                    )),
                }
            }
            Err(e) => warn(&format!(
                "loop attach failed for {}: {e}",
                ext.path.display()
            )),
        }
        init_step(&format!("sqfs {} done", ext.name));
    }
    Ok(mounted)
}

/// Format a 16-byte ext4 UUID as the canonical 8-4-4-4-12 string.
fn format_ext_uuid(raw: &[u8; 16]) -> String {
    let mut out = String::with_capacity(36);
    for (index, byte) in raw.iter().enumerate() {
        if matches!(index, 4 | 6 | 8 | 10) {
            out.push('-');
        }
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Read the ext2/3/4 superblock of `device` and return `(uuid, label)`.
/// Used before udev exists (initramfs), where /dev/disk/by-uuid is empty.
fn ext_superblock_id(device: &Path) -> Option<(String, String)> {
    use std::os::unix::fs::FileExt;
    let file = fs::File::open(device).ok()?;
    let mut sb = [0u8; 1024];
    file.read_exact_at(&mut sb, 1024).ok()?;
    // s_magic at 0x38 inside the superblock (little-endian 0xEF53).
    if u16::from_le_bytes([sb[0x38], sb[0x39]]) != 0xEF53 {
        return None;
    }
    let mut uuid = [0u8; 16];
    uuid.copy_from_slice(&sb[0x68..0x78]);
    if uuid.iter().all(|&b| b == 0) {
        return None;
    }
    let mut label = sb[0x78..0x88].to_vec();
    if let Some(pos) = label.iter().position(|&c| c == 0) {
        label.truncate(pos);
    }
    Some((
        format_ext_uuid(&uuid),
        String::from_utf8_lossy(&label).into_owned(),
    ))
}

/// Find a block device under /dev whose ext4 UUID (or label) matches.
fn find_ext_device(value: &str, by_label: bool) -> Option<String> {
    use std::os::unix::fs::FileTypeExt;
    let entries = fs::read_dir("/dev").ok()?;
    let mut names: Vec<String> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    for name in names {
        if name.starts_with('.') {
            continue;
        }
        let path = Path::new("/dev").join(&name);
        let meta = match fs::metadata(&path) {
            Ok(meta) => meta,
            Err(_) => continue,
        };
        if !meta.file_type().is_block_device() {
            continue;
        }
        if let Some((uuid, label)) = ext_superblock_id(&path) {
            let hit = if by_label { label == value } else { uuid == value };
            if hit {
                return Some(path.to_string_lossy().into_owned());
            }
        }
    }
    None
}

/// Look up a `UUID=<uuid>` / `LABEL=<label>` block device without warning.
/// Returns `None` when the value is not a spec or no matching device is
/// visible yet.
fn lookup_persist_device(raw: &str) -> Option<String> {
    for (prefix, dir, by_label) in [
        ("UUID=", "/dev/disk/by-uuid", false),
        ("LABEL=", "/dev/disk/by-label", true),
    ] {
        if let Some(value) = raw.strip_prefix(prefix) {
            // Empty or path-traversal specs must never resolve to a directory
            // such as /dev/disk/by-uuid/ itself.
            if value.is_empty()
                || value == "."
                || value == ".."
                || value.contains('/')
                || value.contains("..")
            {
                return None;
            }
            let path = Path::new(dir).join(value);
            if let Ok(resolved) = fs::canonicalize(&path) {
                return Some(resolved.to_string_lossy().into_owned());
            }
            // Early boot has no udev: scan block devices' ext4 superblocks.
            if let Some(found) = find_ext_device(value, by_label) {
                return Some(found);
            }
            return None;
        }
    }
    None
}

/// Resolve `UUID=<uuid>` / `LABEL=<label>` to a device node, like the kernel's
/// root= syntax, so `tinyalpine.persist=UUID=...` is stable across boots.
fn resolve_persist_device(raw: &str) -> String {
    for (prefix, dir) in [
        ("UUID=", "/dev/disk/by-uuid"),
        ("LABEL=", "/dev/disk/by-label"),
    ] {
        if let Some(value) = raw.strip_prefix(prefix) {
            if let Some(found) = lookup_persist_device(raw) {
                return found;
            }
            warn(&format!(
                "persist {} no existe ({prefix}{value}); se usa tal cual",
                Path::new(dir).join(value).display()
            ));
            return raw.to_string();
        }
    }
    raw.to_string()
}

/// USB mass storage and virtio disks enumerate asynchronously; wait up to
/// 15 seconds for the persistence device before giving up.
fn resolve_persist_device_wait(raw: &str) -> String {
    let is_spec = raw.starts_with("UUID=") || raw.starts_with("LABEL=");
    if !is_spec {
        for _ in 0..60 {
            if Path::new(raw).exists() {
                return raw.to_string();
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        return raw.to_string();
    }
    for _ in 0..60 {
        if let Some(found) = lookup_persist_device(raw) {
            return found;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    resolve_persist_device(raw)
}

fn mount_persistence(cmd: &Cmdline) -> Option<PathBuf> {
    let device = resolve_persist_device_wait(cmd.persist.as_ref()?);
    let base = PathBuf::from(RUNTIME).join("persist");
    if let Err(e) = fs::create_dir_all(&base) {
        warn(&format!("cannot create persistence mountpoint: {e}"));
        return None;
    }
    let preferred = cmd.persist_fstype.as_deref().unwrap_or("ext4");
    let mut tried: Vec<&str> = Vec::new();
    for fstype in [preferred, "ext4", "vfat"] {
        if tried.contains(&fstype) {
            continue;
        }
        tried.push(fstype);
        match mount_fs(
            Some(device.as_str()),
            &base,
            Some(fstype),
            libc::MS_NOSUID | libc::MS_NODEV,
            None,
        ) {
            Ok(()) => {
                info(&format!("mounted persistence {device} ({fstype}) on {}", base.display()));
                return Some(base);
            }
            Err(e) => warn(&format!("persistence mount as {fstype} failed: {e}")),
        }
    }
    warn(&format!("persistence device {device} could not be mounted; staying volatile"));
    None
}

fn compose_overlay(cmd: &Cmdline, lowers: &[String]) -> io::Result<()> {
    if lowers.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "no squashfs lower layers mounted",
        ));
    }
    fs::create_dir_all(RUNTIME)?;
    let root = Path::new(NEWROOT);
    fs::create_dir_all(root)?;
    let persistence = mount_persistence(cmd);
    let (upper, work) = match persistence {
        Some(base) => {
            let upper = base.join("upper");
            let work = base.join("work");
            fs::create_dir_all(&upper)?;
            fs::create_dir_all(&work)?;
            (upper, work)
        }
        None => {
            let upper = PathBuf::from(RUNTIME).join("upper");
            let work = PathBuf::from(RUNTIME).join("work");
            fs::create_dir_all(&upper)?;
            fs::create_dir_all(&work)?;
            (upper, work)
        }
    };
    let lowerdir = lowers.iter().rev().cloned().collect::<Vec<_>>().join(":");
    let options = format!(
        "lowerdir={},upperdir={},workdir={}",
        lowerdir,
        upper.display(),
        work.display()
    );
    info(&format!("overlay options: {options}"));
    mount_fs(
        Some("overlay"),
        root,
        Some("overlay"),
        libc::MS_NOSUID | libc::MS_NODEV,
        Some(options.as_str()),
    )
}

fn pivot_root(new_root: &str, put_old: &str) -> io::Result<()> {
    let new_c = cstr(new_root)?;
    let old_c = cstr(put_old)?;
    let rc = unsafe {
        libc::syscall(
            libc::SYS_pivot_root,
            new_c.as_ptr() as *const libc::c_char,
            old_c.as_ptr() as *const libc::c_char,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn exec_path(path: &str, argv: &[&str]) {
    let cpath = match cstr(path) {
        Ok(v) => v,
        Err(e) => {
            error(&format!("exec {path}: {e}"));
            return;
        }
    };
    let mut args: Vec<CString> = Vec::with_capacity(argv.len() + 1);
    for arg in argv {
        match CString::new(*arg) {
            Ok(v) => args.push(v),
            Err(_) => {
                error(&format!("exec {path}: invalid argv"));
                return;
            }
        }
    }
    let mut ptrs: Vec<*const libc::c_char> = args.iter().map(|c| c.as_ptr()).collect();
    ptrs.push(ptr::null());
    unsafe {
        libc::execv(cpath.as_ptr(), ptrs.as_ptr());
    }
    error(&format!(
        "exec {path} failed: {}",
        io::Error::last_os_error()
    ));
}

fn emergency_shell() -> ! {
    warn("starting emergency shell");
    for shell in ["/bin/sh", "/sbin/sh"] {
        if Path::new(shell).is_file() {
            exec_path(shell, &[shell]);
        }
    }
    if Path::new("/bin/busybox").is_file() {
        exec_path("/bin/busybox", &["busybox", "sh"]);
    }
    error("no shell available; idling forever");
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

fn exec_real_init(preferred: &str) -> ! {
    let candidates = [
        preferred.to_string(),
        "/sbin/init".to_string(),
        "/bin/init".to_string(),
        "/usr/sbin/init".to_string(),
    ];
    for candidate in candidates {
        if Path::new(&candidate).is_file() {
            info(&format!("exec real init {candidate}"));
            init_step(&format!("exec real init {candidate}"));
            exec_path(&candidate, &[candidate.as_str()]);
        }
    }
    error("no real init found");
    emergency_shell()
}

fn move_mounts(root: &Path) {
    for mountpoint in ["/proc", "/sys", "/dev", "/run", "/tmp"] {
        let target = root.join(mountpoint.trim_start_matches('/'));
        if let Err(e) = fs::create_dir_all(&target) {
            warn(&format!("mkdir {}: {e}", target.display()));
            continue;
        }
        match mount_fs(Some(mountpoint), &target, None, libc::MS_MOVE, None) {
            Ok(()) => info(&format!("moved {mountpoint} to {}", target.display())),
            Err(e) => warn(&format!("move {mountpoint} failed: {e}")),
        }
    }
}

fn mount_devices(root: &Path) {
    let devpts = root.join("dev/pts");
    if fs::create_dir_all(&devpts).is_ok() {
        if let Err(e) = mount_fs(
            Some("devpts"),
            &devpts,
            Some("devpts"),
            libc::MS_NOSUID | libc::MS_NOEXEC,
            Some("mode=0620,gid=5"),
        ) {
            warn(&format!("devpts mount failed: {e}"));
        }
    }
    let shm = root.join("dev/shm");
    if fs::create_dir_all(&shm).is_ok() {
        if let Err(e) = mount_fs(
            Some("tmpfs"),
            &shm,
            Some("tmpfs"),
            libc::MS_NOSUID | libc::MS_NODEV,
            Some("mode=1777"),
        ) {
            warn(&format!("dev/shm mount failed: {e}"));
        }
    }
}

fn write_marker(path: &str) -> io::Result<()> {
    if let Some(parent) = Path::new(path).parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, b"1\n")
}

fn mark_booted() -> io::Result<()> {
    write_marker(BOOTED_MARKER)?;
    // Best effort: /etc lives on the volatile overlay upper and should be
    // writable, but a failure must not prevent the hand-off to stage 2.
    if let Err(error) = write_marker(ROOT_BOOTED_MARKER) {
        warn(&format!(
            "cannot write stage2 root marker {ROOT_BOOTED_MARKER}: {error}"
        ));
    }
    Ok(())
}

/// True when `/` is the composed overlay/SquashFS root rather than the
/// ramfs used by the initramfs. Stage 2 is only entered once this holds.
fn root_is_composed() -> bool {
    let Ok(text) = fs::read_to_string("/proc/mounts") else {
        return false;
    };
    text.lines().any(|line| {
        let mut fields = line.split_whitespace();
        let _source = fields.next();
        match (fields.next(), fields.next()) {
            (Some("/"), Some("overlay")) | (Some("/"), Some("squashfs")) => true,
            _ => false,
        }
    })
}

/// Pure stage-2 decision for the early fast path: a runtime marker only means
/// "we are in stage 2" when `/` is already the composed overlay/SquashFS root.
/// A stray marker on an uncomposed (initramfs) root must fall through to the
/// normal stage-1 flow instead of blindly entering stage 2.
fn stage2_fast_path(runtime_marker: bool, root_composed: bool) -> bool {
    runtime_marker && root_composed
}

/// Pure stage-2 decision, kept separate so it can be unit-tested.
fn detect_stage2(
    cmdline_stage2: bool,
    runtime_marker: bool,
    root_marker: bool,
    root_composed: bool,
) -> bool {
    root_composed && (cmdline_stage2 || runtime_marker || root_marker)
}

fn switch_root(real_init: &str) -> io::Result<()> {
    let root = Path::new(NEWROOT);
    init_step("switch-root begin");
    // The kernel mounts the initramfs root shared; mount moves into a shared
    // parent are rejected with EINVAL. Make the whole tree private first.
    if let Err(e) = mount_fs(
        None,
        Path::new("/"),
        None,
        libc::MS_REC | libc::MS_PRIVATE,
        None,
    ) {
        warn(&format!("cannot make root mount private: {e}"));
    }
    move_mounts(root);
    init_step("switch-root mounts moved");
    mount_devices(root);
    init_step("switch-root devices mounted");
    chdir(root)?;
    // initramfs is rootfs: it can be neither pivot_root()ed nor unmounted
    // (Documentation/filesystems/ramfs-rootfs-initramfs.rst). Move the newly
    // composed root onto / instead, then chroot into it.
    if let Err(e) = mount_fs(Some(NEWROOT), Path::new("/"), None, libc::MS_MOVE, None) {
        warn(&format!("cannot move {NEWROOT} onto /: {e}; trying pivot_root"));
        let put_old = root.join(".oldroot");
        fs::create_dir_all(&put_old)?;
        pivot_root(NEWROOT, "/newroot/.oldroot")?;
        let old = cstr("/.oldroot")?;
        unsafe {
            libc::umount2(old.as_ptr(), libc::MNT_DETACH);
        }
    }
    let dot = cstr(".")?;
    if unsafe { libc::chroot(dot.as_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    chdir(Path::new("/"))?;
    init_step("switch-root chroot ready");
    if let Err(e) = mark_booted() {
        warn(&format!("cannot write stage2 marker {BOOTED_MARKER}: {e}"));
    }
    info("switch root complete");
    init_step("switch-root done");
    exec_real_init(real_init)
}

fn stage2() -> Result<(), InitError> {
    init_step("stage2 begin");
    if !root_is_composed() {
        warn("stage2 requested but / is not an overlay/SquashFS mount");
    }
    info("TinyAlpine init stage2: root already composed, handing over");
    if Path::new(STAGE2_INIT).is_file() {
        info(&format!("exec stage2 init {STAGE2_INIT}"));
        init_step(&format!("exec stage2 init {STAGE2_INIT}"));
        exec_path(STAGE2_INIT, &[STAGE2_INIT]);
        return Err(InitError::new("stage2", io::Error::last_os_error()));
    }
    Err(InitError::new(
        "stage2",
        io::Error::new(io::ErrorKind::NotFound, format!("{STAGE2_INIT} missing")),
    ))
}

fn run() -> Result<(), InitError> {
    // Fast path: in stage 2 /run is already the composed root's tmpfs.
    let runtime_marker = Path::new(BOOTED_MARKER).exists();
    let root_composed = root_is_composed();
    if stage2_fast_path(runtime_marker, root_composed) {
        return stage2();
    }
    if runtime_marker {
        // A stray marker in /run (or one left over from a previous root) must
        // never hand over to stage 2 unless / really is the composed overlay.
        warn("runtime marker present but / is not a composed root; ignoring it");
    }
    info("starting TinyAlpine early init");
    init_step("stage1 begin");
    if unsafe { libc::getpid() } != 1 {
        warn("not running as PID 1; continuing for test/debug purposes");
    }
    init_step("early-mounts begin");
    early_mounts().ctx("early mounts")?;
    init_step("early-mounts done");
    let cmdline_text = fs::read_to_string("/proc/cmdline").unwrap_or_default();
    let cmd = parse_cmdline(&cmdline_text);
    init_step("cmdline parsed");
    // Robust stage-2 detection for the second exec of this binary from the
    // composed root: cmdline flag, root marker or runtime marker, but only
    // when / is actually the overlay/SquashFS root.
    if detect_stage2(
        cmd.stage == Some(2),
        runtime_marker,
        Path::new(ROOT_BOOTED_MARKER).exists(),
        root_composed,
    ) {
        return stage2();
    }
    init_step("zram begin");
    match setup_zram() {
        Ok(Some(device)) => info(&format!("zram ready: {device}")),
        Ok(None) => warn("no zram device configured"),
        Err(e) => warn(&format!("zram setup failed: {e}")),
    }
    init_step("zram done");
    let real_init = cmd
        .init
        .clone()
        .unwrap_or_else(|| "/sbin/init".to_string());
    init_step("extensions begin");
    let extensions = load_extensions(&cmd);
    info(&format!("{} extension(s) configured", extensions.len()));
    let lowers = prepare_lowers(&extensions).ctx("mount extensions")?;
    init_step("extensions done");
    if lowers.is_empty() {
        warn("no extension layers mounted; attempting direct init");
        if Path::new(&real_init).is_file() {
            exec_real_init(&real_init);
        }
        return Err(InitError::new(
            "extensions",
            io::Error::new(io::ErrorKind::NotFound, "no layers and no init"),
        ));
    }
    // Selective coldplug: link the module tree from the mounted layers and
    // load only the drivers that match the boot profile.
    let mode = boot_mode(&cmd);
    let lower_base = Path::new(RUNTIME).join("lower");
    // `tinyalpine.exclude=` blocks modules before any coldplug probe runs.
    if !cmd.exclude.is_empty() {
        info(&format!(
            "cmdline exclusions: {}",
            cmd.exclude.join(",")
        ));
    }
    // Reserve swap space for the coldplug + overlay + userspace peak before
    // those allocations happen: zram must already be active here.
    init_step("tune-memory begin");
    if let Err(e) = tune_memory_pressure() {
        warn(&format!("cannot tune memory pressure: {e}"));
    }
    init_step("tune-memory done");
    init_step("coldplug begin");
    match coldplug::run_with_exclusions(&mode, &lower_base, &cmd.exclude) {
        Ok(report) => info(&format!(
            "coldplug profile={} loaded={} skipped={} mounted={}",
            report.profile,
            report.loaded,
            report.skipped,
            if report.modules_mounted.is_empty() { "none" } else { &report.modules_mounted }
        )),
        Err(e) => warn(&format!("coldplug failed: {e}")),
    }
    init_step("coldplug done");
    init_step("overlay begin");
    compose_overlay(&cmd, &lowers).ctx("compose overlay")?;
    init_step("overlay done");
    switch_root(&real_init).ctx("switch root")?;
    Ok(())
}

fn main() {
    // Keep a Rust panic visible even when stdout/stderr point at a dead
    // preferred console; with panic=abort the hook runs before abort().
    std::panic::set_hook(Box::new(|info| {
        error(&format!("PANIC: {info}"));
    }));
    if let Err(e) = run() {
        error(&format!("fatal: {e}"));
    }
    emergency_shell();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferred_console_is_the_last_console_token() {
        assert_eq!(
            preferred_console("console=tty0 console=ttyS0,115200 loglevel=4"),
            Some("ttyS0,115200")
        );
        assert_eq!(
            preferred_console("console=ttyS0,115200 console=tty0"),
            Some("tty0")
        );
        assert_eq!(preferred_console("loglevel=4"), None);
    }

    #[test]
    fn meminfo_parses_total() {
        let text = "MemTotal:       2048000 kB\nMemFree:  1000 kB\n";
        assert_eq!(parse_meminfo(text, "MemTotal:").unwrap(), 2_048_000);
        assert!(parse_meminfo(text, "SwapTotal:").is_err());
    }

    #[test]
    fn zram_size_is_half_capped_and_aligned() {
        // 2 GiB RAM -> 1 GiB, capped at ZRAM_MAX_BYTES (512 MiB).
        assert_eq!(choose_zram_size(2_097_152, 4096), 512 * 1024 * 1024);
        // 512 MiB RAM -> 256 MiB (half, under the cap).
        assert_eq!(choose_zram_size(524_288, 4096), 256 * 1024 * 1024);
        // Small guests get all of RAM; the switch at 128 MiB is documented.
        assert_eq!(choose_zram_size(65_536, 4096), 64 * 1024 * 1024);
        assert_eq!(choose_zram_size(127 * 1024, 4096), 127 * 1024 * 1024);
        assert_eq!(choose_zram_size(128 * 1024, 4096), 64 * 1024 * 1024);
        // Very small RAM clamps to the minimum.
        assert_eq!(choose_zram_size(16_384, 4096), 16 * 1024 * 1024);
        assert_eq!(choose_zram_size(1_000_000, 4096) % 4096, 0);
    }

    #[test]
    fn swap_header_layout_is_valid() {
        let header = build_swap_header(4096, 16 * 1024 * 1024, [7u8; 16]).unwrap();
        assert_eq!(header.len(), 4096);
        assert_eq!(&header[1024..1028], &1u32.to_le_bytes());
        assert_eq!(&header[1028..1032], &((4096u32 - 1).to_le_bytes()));
        assert_eq!(&header[1036..1052], &[7u8; 16]);
        assert_eq!(&header[4096 - 10..], b"SWAPSPACE2");
    }

    #[test]
    fn swap_header_rejects_tiny_area() {
        assert!(build_swap_header(4096, 0, [0u8; 16]).is_err());
        assert!(build_swap_header(512, 4096, [0u8; 16]).is_err());
    }

    #[test]
    fn cmdline_extracts_tinyalpine_keys() {
        let cmd = parse_cmdline(
            "quiet loglevel=3 tinyalpine.ext=/ext/base.sqfs tinyalpine.ext=/ext/app.sqfs \
             tinyalpine.persist=/dev/sda1 tinyalpine.persist.fstype=ext4 tinyalpine.init=/sbin/init",
        );
        assert_eq!(cmd.ext.len(), 2);
        assert_eq!(cmd.persist.as_deref(), Some("/dev/sda1"));
        assert_eq!(cmd.persist_fstype.as_deref(), Some("ext4"));
        assert_eq!(cmd.init.as_deref(), Some("/sbin/init"));
    }

    #[test]
    fn cmdline_respects_generic_init() {
        let cmd = parse_cmdline("init=/bin/sh");
        assert_eq!(cmd.init.as_deref(), Some("/bin/sh"));
    }

    #[test]
    fn cmdline_parses_stage_flag() {
        assert_eq!(parse_cmdline("tinyalpine.stage=2").stage, Some(2));
        assert_eq!(parse_cmdline("tinyalpine.stage=one").stage, None);
        assert_eq!(parse_cmdline("").stage, None);
    }

    #[test]
    fn cmdline_parses_exclusions_and_profile() {
        let cmd = parse_cmdline(
            "tinyalpine.profile=desktop tinyalpine.exclude=snd_hda_intel,btusb tinyalpine.exclude=uvcvideo",
        );
        assert_eq!(cmd.mode.as_deref(), Some("desktop"));
        assert_eq!(cmd.exclude, vec!["snd_hda_intel", "btusb", "uvcvideo"]);
        // Repeats and blanks are de-duplicated.
        let cmd = parse_cmdline("tinyalpine.exclude=snd, snd,,");
        assert_eq!(cmd.exclude, vec!["snd"]);
        // `mode=` keeps working and `profile=` wins when both are given.
        assert_eq!(parse_cmdline("tinyalpine.mode=server").mode.as_deref(), Some("server"));
    }

    #[test]
    fn persist_uuid_is_kept_and_resolved_lazily() {
        let cmd = parse_cmdline("tinyalpine.persist=UUID=1234-abcd");
        assert_eq!(cmd.persist.as_deref(), Some("UUID=1234-abcd"));
        // A missing UUID warns and keeps the raw value (no panic).
        assert_eq!(resolve_persist_device("UUID=no-such-uuid"), "UUID=no-such-uuid");
        assert_eq!(resolve_persist_device("/dev/vda"), "/dev/vda");
        // Empty or traversal specs must never resolve to a /dev/disk directory.
        assert_eq!(lookup_persist_device("UUID="), None);
        assert_eq!(lookup_persist_device("LABEL="), None);
        assert_eq!(lookup_persist_device("UUID=.."), None);
        assert_eq!(lookup_persist_device("LABEL=../etc"), None);
    }

    #[test]
    fn ext4_superblock_uuid_and_label_are_parsed() {
        let dir = std::env::temp_dir().join(format!("tinyalpine-uuid-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let image = dir.join("persist.ext4");
        let mut bytes = vec![0u8; 2048];
        bytes[1024 + 0x38..1024 + 0x3a].copy_from_slice(&0xEF53u16.to_le_bytes());
        let uuid: [u8; 16] = [
            0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0xde, 0xf0, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66,
            0x77, 0x88,
        ];
        bytes[1024 + 0x68..1024 + 0x78].copy_from_slice(&uuid);
        bytes[1024 + 0x78..1024 + 0x7b].copy_from_slice(b"TAP");
        fs::write(&image, &bytes).unwrap();
        let (parsed_uuid, label) = ext_superblock_id(&image).unwrap();
        assert_eq!(parsed_uuid, "12345678-9abc-def0-1122-334455667788");
        assert_eq!(label, "TAP");
        // Garbage / missing magic is ignored instead of yielding an id.
        let junk = dir.join("junk.img");
        fs::write(&junk, vec![0u8; 4096]).unwrap();
        assert!(ext_superblock_id(&junk).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stage2_fast_path_needs_a_composed_root() {
        // A stray /run marker alone must never enter stage 2.
        assert!(!stage2_fast_path(true, false));
        assert!(!stage2_fast_path(false, false));
        assert!(!stage2_fast_path(false, true));
        assert!(stage2_fast_path(true, true));
    }

    #[test]
    fn stage2_requires_a_composed_root() {
        // Any marker/flag alone is not enough: the overlay must be mounted.
        assert!(!detect_stage2(true, false, false, false));
        assert!(!detect_stage2(false, true, false, false));
        assert!(!detect_stage2(false, false, true, false));
        assert!(detect_stage2(true, false, false, true));
        assert!(detect_stage2(false, true, false, true));
        assert!(detect_stage2(false, false, true, true));
        // No signal at all stays in stage 1 even on an overlay root.
        assert!(!detect_stage2(false, false, false, true));
        // And an uncomposed root with no signals stays in stage 1.
        assert!(!detect_stage2(false, false, false, false));
    }

    #[test]
    fn extension_lines_parse_names_and_comments() {
        let exts = parse_extension_lines("# comment\n\nbase /ext/base.sqfs\n/ext/app.sqfs\n");
        assert_eq!(exts.len(), 2);
        assert_eq!(exts[0].name, "base");
        assert_eq!(exts[0].path, PathBuf::from("/ext/base.sqfs"));
        assert_eq!(exts[1].name, "app");
    }

    #[test]
    fn names_are_sanitized() {
        assert_eq!(sanitize_name("a b/c"), "a_b_c");
        assert_eq!(sanitize_name(".."), "ext");
        assert_eq!(sanitize_name("base-1.2"), "base-1.2");
    }
}
