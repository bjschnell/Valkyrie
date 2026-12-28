//! The agent running in a shell session's foreground. A `claude` typed at the prompt
//! got no hooks, but the session can still show its name and read its screen.

use std::collections::VecDeque;
use std::path::Path;

/// Processes looked at per check, so a fork bomb in the foreground costs nothing.
const MAX_PROCS: usize = 64;

/// The agent in foreground process group `pgrp`, and its pid: the one nearest the
/// group's leader, which may be a wrapper script that started it.
pub fn agent(pgrp: i32) -> Option<(&'static str, i32)> {
    let mut queue = VecDeque::from([pgrp]);
    let mut looked = 0;
    while let Some(pid) = queue.pop_front() {
        looked += 1;
        if looked > MAX_PROCS {
            break;
        }
        if let Some(agent) = cmdline(pid).and_then(|argv| agent_of(&argv)) {
            return Some((agent, pid));
        }
        // Background jobs a wrapper started are in other groups. Windows has no
        // groups: `pgrp` is the session's program, and all below it count.
        queue.extend(
            children(pid)
                .into_iter()
                .filter(|&child| cfg!(windows) || group_of(child) == Some(pgrp)),
        );
    }
    None
}

/// The agent a command line runs: its program, or the script a JS runtime runs
/// (`node …/bin/codex.js`). Other programs' arguments never count (`vim claude.md`).
pub(crate) fn agent_of(argv: &[String]) -> Option<&'static str> {
    let stem = |arg: &String| {
        Path::new(arg)
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::to_owned)
    };
    let known = |name: &str| {
        let adapter = valkyrie_agents::by_name(name);
        (adapter.name() != "generic").then(|| adapter.name())
    };
    let program = stem(argv.first()?)?;
    if let Some(agent) = known(&program) {
        return Some(agent);
    }
    match program.as_str() {
        "node" | "bun" | "deno" => {
            let script = argv.get(1)?;
            // npm's Windows shim runs the package's `cli.js`, not a `claude` link.
            let package = Path::new(script).parent().and_then(|p| p.file_name());
            if stem(script).as_deref() == Some("cli") && package.is_some_and(|p| p == "claude-code")
            {
                return known("claude");
            }
            known(&stem(script)?)
        }
        _ => None,
    }
}

pub(crate) use sys::{age, cmdline_n, environ, pids};
use sys::{children, group_of, name, parent, uid};
pub use sys::{cwd, started, tty};

/// Whether `pid` runs as this process's user.
#[cfg(unix)]
pub(crate) fn ours(pid: i32) -> bool {
    // SAFETY: getuid cannot fail.
    uid(pid) == Some(unsafe { libc::getuid() })
}

#[cfg(not(unix))]
pub(crate) fn ours(_: i32) -> bool {
    false
}

/// What `pid` was started with for `key`, from the environment it was exec'd
/// with (what it set since is its own). `None` where the OS doesn't show it
/// (Windows) or it isn't set.
pub fn env_var(pid: i32, key: &str) -> Option<String> {
    let prefix = format!("{key}=");
    environ(pid)?
        .into_iter()
        .find_map(|kv| kv.strip_prefix(&prefix).map(str::to_owned))
}

/// The first two arguments: enough to tell the program and a runtime's script.
fn cmdline(pid: i32) -> Option<Vec<String>> {
    cmdline_n(pid, 2)
}

/// The agent `pid` runs, by its command line (see `agent_of`).
pub fn agent_running(pid: i32) -> Option<&'static str> {
    cmdline(pid).and_then(|argv| agent_of(&argv))
}

/// Whether `pid` runs the desktop app (`valk-desktop`), which pairs its own
/// window (ADR-0020 §5). By its name, as the bridge is told: a process that
/// takes the name to get a pairing link could write `devices.json` as easily.
pub fn is_desktop_app(pid: i32) -> bool {
    cmdline_n(pid, 1).is_some_and(|argv| desktop_argv(&argv))
}

fn desktop_argv(argv: &[String]) -> bool {
    argv.first()
        .and_then(|program| valkyrie_agents::program_name(program))
        == Some("valk-desktop")
}

/// Whether `pid` runs `valk bridge`, the far end of `valk --remote` (DESIGN §8.1),
/// started over SSH: `None` when it isn't one. Else who the other machine said
/// runs it: `Some(None)` the user, `Some(Some(agent))` an agent there.
///
/// Only below `sshd`: a `valk bridge` an agent leaves running here, detached, is
/// as unknown as any other detached process. One that came in over SSH holds the
/// user's SSH credentials, as `ssh -t host valk` does, which counts as the user.
/// The `sshd` must run as another user (the privileged monitor, root): a
/// process can rewrite its own command line to read `sshd: me@notty`, but not
/// run as root. The name it gives is a label, not a check: whoever holds the
/// user's SSH key is the user on this machine.
pub fn remote_bridge(pid: i32) -> Option<Option<String>> {
    let who = cmdline_n(pid, 8).and_then(|argv| remote_bridge_argv(&argv))?;
    let me = uid(pid)?;
    ancestry(pid)
        .into_iter()
        .skip(1)
        .any(|up| uid(up).is_some_and(|u| u != me) && name(up).is_some_and(|n| sshd_name(&n)))
        .then_some(who)
}

/// `sshd` as it runs a login: `sshd: me@notty`, `sshd-session: me@notty`, or by
/// its path or the kernel's short name.
fn sshd_name(program: &str) -> bool {
    valkyrie_agents::program_name(program).is_some_and(|name| name.starts_with("sshd"))
}

/// `valk [--socket S] bridge [--agent NAME]`, and who it says runs it.
fn remote_bridge_argv(argv: &[String]) -> Option<Option<String>> {
    let (program, args) = argv.split_first()?;
    if !matches!(valkyrie_agents::program_name(program), Some("valk" | "v")) {
        return None;
    }
    let mut args = args.iter();
    loop {
        match args.next()?.as_str() {
            "--socket" => {
                args.next()?;
            }
            a if a.starts_with("--socket=") => {}
            "bridge" => break,
            _ => return None,
        }
    }
    match (args.next().map(String::as_str), args.next(), args.next()) {
        (None, ..) => Some(None),
        (Some("--agent"), Some(name), None) => Some(Some(agent_label(name))),
        _ => None,
    }
}

/// An agent's name as another machine sent it, made safe to show.
fn agent_label(name: &str) -> String {
    let name: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .take(32)
        .collect();
    let name = if name.is_empty() { "an agent" } else { &name };
    format!("{name} on another machine")
}

/// A terminal device as (major, minor), comparable across how each OS encodes it.
#[cfg_attr(windows, allow(dead_code))]
pub fn dev_key(major: u32, minor: u32) -> u64 {
    (u64::from(major) << 32) | u64::from(minor)
}

/// `pid` and the processes above it, nearest first, up to `MAX_PROCS`.
pub fn ancestry(pid: i32) -> Vec<i32> {
    let mut chain = vec![pid];
    while chain.len() < MAX_PROCS
        && let Some(up) = parent(*chain.last().unwrap())
        && up > 1
        && !chain.contains(&up)
    {
        chain.push(up);
    }
    chain
}

/// Linux: everything is in `/proc`.
#[cfg(target_os = "linux")]
mod sys {
    use std::path::PathBuf;

    /// A process's working directory.
    pub fn cwd(pid: i32) -> Option<PathBuf> {
        std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
    }

    /// The environment it was exec'd with, as `KEY=value` strings.
    pub fn environ(pid: i32) -> Option<Vec<String>> {
        let raw = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
        Some(
            raw.split(|&b| b == 0)
                .filter(|kv| !kv.is_empty())
                .map(|kv| String::from_utf8_lossy(kv).into_owned())
                .collect(),
        )
    }

    /// The first `n` arguments.
    pub fn cmdline_n(pid: i32, n: usize) -> Option<Vec<String>> {
        let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        Some(
            raw.split(|&b| b == 0)
                .filter(|a| !a.is_empty())
                .take(n)
                .map(|a| String::from_utf8_lossy(a).into_owned())
                .collect(),
        )
    }

    /// Children of every thread (a JS runtime spawns from worker threads).
    pub fn children(pid: i32) -> Vec<i32> {
        let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) else {
            return Vec::new();
        };
        tasks
            .flatten()
            .filter_map(|task| std::fs::read_to_string(task.path().join("children")).ok())
            .flat_map(|list| {
                list.split_whitespace()
                    .filter_map(|p| p.parse().ok())
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// Field 5 of `/proc/<pid>/stat`, counted after the parenthesized command name,
    /// which may itself hold spaces and parentheses.
    pub fn group_of(pid: i32) -> Option<i32> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let rest = &stat[stat.rfind(')')? + 1..];
        rest.split_whitespace().nth(2)?.parse().ok()
    }

    /// Field 4 of `/proc/<pid>/stat`.
    pub fn parent(pid: i32) -> Option<i32> {
        stat_field(pid, 4)
    }

    /// The user a process runs as: the owner of its `/proc` entry.
    pub fn uid(pid: i32) -> Option<u32> {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(format!("/proc/{pid}"))
            .ok()
            .map(|m| m.uid())
    }

    /// The program, as its command line names it (`sshd: me@notty`).
    pub fn name(pid: i32) -> Option<String> {
        cmdline_n(pid, 1)?.into_iter().next()
    }

    /// The controlling terminal (field 7, `tty_nr`), as `dev_key`; `None` without one.
    pub fn tty(pid: i32) -> Option<u64> {
        let nr: u64 = stat_field(pid, 7)?;
        let major = (nr >> 8) & 0xfff;
        let minor = (nr & 0xff) | ((nr >> 12) & 0xfff00);
        (nr != 0).then(|| super::dev_key(major as u32, minor as u32))
    }

    /// When the process started (field 22, clock ticks since boot): with the pid,
    /// it names one process, even after the pid is reused.
    pub fn started(pid: i32) -> Option<u64> {
        stat_field(pid, 22)
    }

    /// Every process.
    pub fn pids() -> Vec<i32> {
        std::fs::read_dir("/proc")
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|p| p.file_name().to_str()?.parse().ok())
            .collect()
    }

    /// How long ago the process started.
    pub fn age(pid: i32) -> Option<std::time::Duration> {
        // SAFETY: sysconf only reads.
        let tick = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        let up = std::fs::read_to_string("/proc/uptime").ok()?;
        let up: f64 = up.split_whitespace().next()?.parse().ok()?;
        let started = started(pid)? as f64 / (tick > 0).then_some(tick as f64)?;
        std::time::Duration::try_from_secs_f64((up - started).max(0.0)).ok()
    }

    /// Field `n` (from 1) of `/proc/<pid>/stat`, counted past the command name.
    fn stat_field<T: std::str::FromStr>(pid: i32, n: usize) -> Option<T> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let rest = &stat[stat.rfind(')')? + 1..];
        rest.split_whitespace().nth(n - 3)?.parse().ok()
    }
}

/// macOS: libproc and `sysctl`, as tmux does it.
#[cfg(target_os = "macos")]
mod sys {
    use std::ffi::CStr;
    use std::path::PathBuf;

    pub fn cwd(pid: i32) -> Option<PathBuf> {
        // SAFETY: zeroed is a valid proc_vnodepathinfo; proc_pidinfo fills at most
        // the size given.
        let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
        let n = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDVNODEPATHINFO,
                0,
                (&mut info as *mut libc::proc_vnodepathinfo).cast(),
                size,
            )
        };
        if n != size {
            return None;
        }
        // SAFETY: the kernel NUL-terminates the path inside the array.
        let path = unsafe { CStr::from_ptr(info.pvi_cdir.vip_path.as_ptr().cast()) };
        let path = path.to_str().ok()?;
        (!path.is_empty()).then(|| PathBuf::from(path))
    }

    /// `KERN_PROCARGS2`: argc, the executable path, padding, then argv and the
    /// environment, each NUL-terminated.
    fn procargs(pid: i32) -> Option<(usize, Vec<String>)> {
        let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
        let mut size: libc::size_t = 0;
        // SAFETY: a size query with no buffer.
        let ok = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                3,
                std::ptr::null_mut(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if ok != 0 || size < 4 {
            return None;
        }
        let mut buf = vec![0u8; size];
        // SAFETY: `buf` holds `size` bytes.
        let ok = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                3,
                buf.as_mut_ptr().cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if ok != 0 || size < 4 {
            return None;
        }
        buf.truncate(size);
        let argc = i32::from_ne_bytes(buf[..4].try_into().ok()?).max(0) as usize;
        let rest = &buf[4..];
        // Past the executable path and the NULs after it.
        let start = rest.iter().position(|&b| b == 0)?;
        let rest = &rest[start..];
        let strings = &rest[rest.iter().position(|&b| b != 0)?..];
        Some((
            argc,
            strings
                .split(|&b| b == 0)
                .map(|a| String::from_utf8_lossy(a).into_owned())
                .collect(),
        ))
    }

    /// The first `n` arguments.
    pub fn cmdline_n(pid: i32, n: usize) -> Option<Vec<String>> {
        let (argc, strings) = procargs(pid)?;
        Some(strings.into_iter().take(argc.min(n)).collect())
    }

    /// The environment it was exec'd with: what follows argv, up to an empty
    /// string.
    pub fn environ(pid: i32) -> Option<Vec<String>> {
        let (argc, strings) = procargs(pid)?;
        Some(
            strings
                .into_iter()
                .skip(argc)
                .take_while(|kv| !kv.is_empty())
                .collect(),
        )
    }

    pub fn children(pid: i32) -> Vec<i32> {
        let mut pids = vec![0 as libc::pid_t; 256];
        let bytes = (pids.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
        // SAFETY: the buffer holds `bytes` bytes.
        let n = unsafe { libc::proc_listchildpids(pid, pids.as_mut_ptr().cast(), bytes) };
        pids.truncate(n.max(0) as usize);
        pids
    }

    pub fn group_of(pid: i32) -> Option<i32> {
        // SAFETY: getpgid only reads.
        let group = unsafe { libc::getpgid(pid) };
        (group > 0).then_some(group)
    }

    fn bsdinfo(pid: i32) -> Option<libc::proc_bsdinfo> {
        // SAFETY: zeroed is a valid proc_bsdinfo; proc_pidinfo fills at most the
        // size given.
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        let n = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                (&mut info as *mut libc::proc_bsdinfo).cast(),
                size,
            )
        };
        (n == size).then_some(info)
    }

    pub fn parent(pid: i32) -> Option<i32> {
        bsdinfo(pid).map(|i| i.pbi_ppid as i32)
    }

    /// The short form, which macOS gives about any user's process: a root
    /// `sshd` is what the bridge's trust rests on, and `bsdinfo` and the
    /// command line are this user's processes only.
    fn shortinfo(pid: i32) -> Option<libc::proc_bsdshortinfo> {
        // SAFETY: zeroed is a valid proc_bsdshortinfo; proc_pidinfo fills at
        // most the size given.
        let mut info: libc::proc_bsdshortinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_bsdshortinfo>() as libc::c_int;
        let n = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDT_SHORTBSDINFO,
                0,
                (&mut info as *mut libc::proc_bsdshortinfo).cast(),
                size,
            )
        };
        (n == size).then_some(info)
    }

    pub fn uid(pid: i32) -> Option<u32> {
        shortinfo(pid).map(|i| i.pbsi_uid)
    }

    /// The kernel's name for the program (`sshd`, `sshd-session`), up to 16
    /// bytes.
    pub fn name(pid: i32) -> Option<String> {
        let info = shortinfo(pid)?;
        let bytes: Vec<u8> = info
            .pbsi_comm
            .iter()
            .take_while(|&&c| c != 0)
            .map(|&c| c as u8)
            .collect();
        String::from_utf8(bytes).ok()
    }

    pub fn tty(pid: i32) -> Option<u64> {
        let dev = bsdinfo(pid)?.e_tdev as libc::dev_t;
        (dev != 0 && dev != libc::dev_t::MAX)
            .then(|| super::dev_key(libc::major(dev) as u32, libc::minor(dev) as u32))
    }

    pub fn started(pid: i32) -> Option<u64> {
        let info = bsdinfo(pid)?;
        Some(info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec)
    }

    /// Every process.
    pub fn pids() -> Vec<i32> {
        // SAFETY: with no buffer it only says how many there are.
        let n = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
        // Room for those that start meanwhile.
        let mut pids = vec![0 as libc::pid_t; n.max(0) as usize + 64];
        let bytes = (pids.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
        // SAFETY: the buffer holds `bytes` bytes.
        let n = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
        pids.truncate(n.max(0) as usize);
        pids
    }

    /// How long ago the process started.
    pub fn age(pid: i32) -> Option<std::time::Duration> {
        let at = std::time::UNIX_EPOCH + std::time::Duration::from_micros(started(pid)?);
        at.elapsed().ok()
    }
}

/// Windows: a Toolhelp snapshot for the process tree, and each process's own
/// memory (its PEB) for its command line and directory.
#[cfg(windows)]
mod sys {
    use crate::lock::Locked;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use windows_sys::Wdk::System::Threading::{
        NtQueryInformationProcess, ProcessBasicInformation, ProcessCommandLineInformation,
    };
    use windows_sys::Win32::Foundation::{
        CloseHandle, FILETIME, HANDLE, HLOCAL, INVALID_HANDLE_VALUE, LocalFree, UNICODE_STRING,
    };
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_VM_READ,
    };
    use windows_sys::Win32::UI::Shell::CommandLineToArgvW;

    struct Proc {
        pid: u32,
        parent: u32,
        exe: String,
    }

    /// Every process, from a snapshot at most this old: one look at a session's
    /// tree takes several.
    const SNAPSHOT_FOR: Duration = Duration::from_millis(200);

    fn procs() -> Arc<Vec<Proc>> {
        static LAST: Mutex<Option<(Instant, Arc<Vec<Proc>>)>> = Mutex::new(None);
        let mut last = LAST.locked();
        if let Some((at, procs)) = &*last
            && at.elapsed() < SNAPSHOT_FOR
        {
            return procs.clone();
        }
        let procs = Arc::new(snapshot());
        *last = Some((Instant::now(), procs.clone()));
        procs
    }

    fn snapshot() -> Vec<Proc> {
        let mut out = Vec::new();
        // SAFETY: a snapshot handle we close, and an entry sized as the API wants.
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE {
                return out;
            }
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            let mut ok = Process32FirstW(snap, &mut entry);
            while ok != 0 {
                let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(260);
                out.push(Proc {
                    pid: entry.th32ProcessID,
                    parent: entry.th32ParentProcessID,
                    exe: String::from_utf16_lossy(&entry.szExeFile[..len]),
                });
                ok = Process32NextW(snap, &mut entry);
            }
            CloseHandle(snap);
        }
        out
    }

    /// An open process handle, closed on drop.
    struct Process(HANDLE);

    impl Process {
        fn open(pid: i32, access: u32) -> Option<Process> {
            // SAFETY: plain call; a null handle means failure.
            let handle = unsafe { OpenProcess(access, 0, u32::try_from(pid).ok()?) };
            (!handle.is_null()).then_some(Process(handle))
        }

        /// A `T` at `address` in the process's memory.
        fn read<T: Copy>(&self, address: usize) -> Option<T> {
            let mut value = std::mem::MaybeUninit::<T>::uninit();
            let mut got = 0;
            // SAFETY: reads into a buffer of exactly size_of::<T>().
            let ok = unsafe {
                ReadProcessMemory(
                    self.0,
                    address as *const _,
                    value.as_mut_ptr().cast(),
                    size_of::<T>(),
                    &mut got,
                )
            };
            // SAFETY: fully written when the call read all of it.
            (ok != 0 && got == size_of::<T>()).then(|| unsafe { value.assume_init() })
        }
    }

    impl Drop for Process {
        fn drop(&mut self) {
            // SAFETY: we opened it.
            unsafe { CloseHandle(self.0) };
        }
    }

    /// `PROCESS_BASIC_INFORMATION`, whose windows-sys type needs another feature.
    #[repr(C)]
    struct BasicInfo {
        exit_status: i32,
        peb: usize,
        affinity: usize,
        priority: i32,
        pid: usize,
        parent: usize,
    }

    /// The process's current directory, from its PEB: `ProcessParameters` at 0x20,
    /// whose `CurrentDirectory.DosPath` is a UNICODE_STRING at 0x38 (64-bit layout,
    /// which this build and the processes it reads share).
    #[cfg(target_pointer_width = "64")]
    pub fn cwd(pid: i32) -> Option<PathBuf> {
        let process = Process::open(pid, PROCESS_QUERY_INFORMATION | PROCESS_VM_READ)?;
        // SAFETY: zeroed is a valid BasicInfo, which the call fills.
        let mut info: BasicInfo = unsafe { std::mem::zeroed() };
        let mut len = 0;
        // SAFETY: the buffer holds the size given.
        let status = unsafe {
            NtQueryInformationProcess(
                process.0,
                ProcessBasicInformation,
                (&raw mut info).cast(),
                size_of::<BasicInfo>() as u32,
                &mut len,
            )
        };
        if status != 0 || info.peb == 0 {
            return None;
        }
        let params: usize = process.read(info.peb + 0x20)?;
        let length: u16 = process.read(params + 0x38)?;
        let buffer: usize = process.read(params + 0x38 + 8)?;
        if length == 0 || !length.is_multiple_of(2) || buffer == 0 {
            return None;
        }
        let mut wide = vec![0u16; length as usize / 2];
        let mut got = 0;
        // SAFETY: reads into a buffer of exactly `length` bytes.
        let ok = unsafe {
            ReadProcessMemory(
                process.0,
                buffer as *const _,
                wide.as_mut_ptr().cast(),
                length as usize,
                &mut got,
            )
        };
        if ok == 0 || got != length as usize {
            return None;
        }
        let mut dir = String::from_utf16(&wide).ok()?;
        // `C:\repo\`, except a drive's root.
        if dir.len() > 3 && dir.ends_with('\\') {
            dir.pop();
        }
        Some(PathBuf::from(dir))
    }

    #[cfg(not(target_pointer_width = "64"))]
    pub fn cwd(_: i32) -> Option<PathBuf> {
        None
    }

    /// Not read: another process's environment is in its memory, and a session
    /// that left its tree stays unknown here, as before (backlog #322).
    pub fn environ(_: i32) -> Option<Vec<String>> {
        None
    }

    /// The first `n` arguments, split as the C runtime would.
    pub fn cmdline_n(pid: i32, n: usize) -> Option<Vec<String>> {
        let process = Process::open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
        let mut buf = vec![0u64; 512];
        loop {
            let mut len = 0u32;
            // SAFETY: the buffer holds the size given; it starts with a
            // UNICODE_STRING pointing into itself.
            let status = unsafe {
                NtQueryInformationProcess(
                    process.0,
                    ProcessCommandLineInformation,
                    buf.as_mut_ptr().cast(),
                    (buf.len() * 8) as u32,
                    &mut len,
                )
            };
            if status == 0 {
                break;
            }
            // STATUS_INFO_LENGTH_MISMATCH: `len` says how much it needs.
            if (len as usize) <= buf.len() * 8 || len > 1 << 20 {
                return None;
            }
            buf = vec![0u64; (len as usize).div_ceil(8)];
        }
        // SAFETY: the call above filled a UNICODE_STRING whose buffer lies in `buf`.
        let line: Vec<u16> = unsafe {
            let s = &*(buf.as_ptr() as *const UNICODE_STRING);
            if s.Buffer.is_null() {
                return None;
            }
            std::slice::from_raw_parts(s.Buffer, s.Length as usize / 2).to_vec()
        };
        split_args(&line, n)
    }

    fn split_args(line: &[u16], n: usize) -> Option<Vec<String>> {
        let line: Vec<u16> = line.iter().copied().chain([0]).collect();
        let mut argc = 0;
        // SAFETY: a NUL-terminated string; the result is freed below.
        let argv = unsafe { CommandLineToArgvW(line.as_ptr(), &mut argc) };
        if argv.is_null() {
            return None;
        }
        let args = (0..argc.max(0) as usize)
            .take(n)
            .map(|i| {
                // SAFETY: CommandLineToArgvW gave `argc` NUL-terminated strings.
                unsafe {
                    let arg = *argv.add(i);
                    let len = (0..).take_while(|&j| *arg.add(j) != 0).count();
                    String::from_utf16_lossy(std::slice::from_raw_parts(arg, len))
                }
            })
            .collect();
        // SAFETY: allocated by CommandLineToArgvW.
        unsafe { LocalFree(argv as HLOCAL) };
        Some(args)
    }

    pub fn children(pid: i32) -> Vec<i32> {
        procs()
            .iter()
            .filter(|p| p.parent as i32 == pid && p.pid as i32 != pid)
            .map(|p| p.pid as i32)
            .collect()
    }

    /// Not listed here: `valk doctor` looks for stray daemons on unix only.
    pub fn pids() -> Vec<i32> {
        Vec::new()
    }

    pub fn age(_: i32) -> Option<std::time::Duration> {
        None
    }

    /// No process groups on Windows (`agent` takes every descendant).
    pub fn group_of(_: i32) -> Option<i32> {
        None
    }

    /// No `sshd` to trust on Windows (`foreground::remote_bridge`).
    pub fn uid(_: i32) -> Option<u32> {
        None
    }

    pub fn name(_: i32) -> Option<String> {
        None
    }

    /// The process that started `pid`, if it is still that one: Windows keeps a
    /// dead parent's pid, which a newer process may have since.
    pub fn parent(pid: i32) -> Option<i32> {
        let up = procs().iter().find(|p| p.pid as i32 == pid)?.parent as i32;
        (up > 0 && started(up)? <= started(pid)?).then_some(up)
    }

    /// Windows has no controlling terminal. Its nearest stand-in: `pid` runs under a
    /// terminal or the desktop, by an unbroken line of parents, so someone started
    /// it by hand. Sessions run under the daemon, which `caller` finds first.
    pub fn tty(pid: i32) -> Option<u64> {
        const HOSTS: &[&str] = &[
            "windowsterminal.exe",
            "openconsole.exe",
            "conhost.exe",
            "explorer.exe",
            "sshd.exe",
            "wezterm-gui.exe",
            "alacritty.exe",
            "mintty.exe",
            "conemu64.exe",
            "tabby.exe",
            "code.exe",
            "cursor.exe",
        ];
        let procs = procs();
        let exe = |pid: i32| {
            procs
                .iter()
                .find(|p| p.pid as i32 == pid)
                .map(|p| p.exe.to_ascii_lowercase())
        };
        super::ancestry(pid)
            .into_iter()
            .skip(1)
            .any(|up| exe(up).is_some_and(|e| HOSTS.contains(&e.as_str())))
            .then_some(0)
    }

    /// When the process started (100 ns since 1601): with the pid, it names one
    /// process, even after the pid is reused.
    pub fn started(pid: i32) -> Option<u64> {
        let process = Process::open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        // SAFETY: valid out pointers.
        let ok = unsafe {
            GetProcessTimes(process.0, &mut created, &mut exited, &mut kernel, &mut user)
        };
        (ok != 0)
            .then(|| (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn splits_a_command_line_as_the_runtime_does() {
            let line: Vec<u16> = r#""C:\Program Files\node.exe" C:\x\codex.js --yolo"#
                .encode_utf16()
                .collect();
            assert_eq!(
                super::split_args(&line, 2).unwrap(),
                [r"C:\Program Files\node.exe", r"C:\x\codex.js"]
            );
        }
    }
}

/// Elsewhere: no agent detection; sessions keep their spawn directory.
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod sys {
    pub fn pids() -> Vec<i32> {
        Vec::new()
    }
    pub fn age(_: i32) -> Option<std::time::Duration> {
        None
    }
    pub fn cwd(_: i32) -> Option<std::path::PathBuf> {
        None
    }
    pub fn cmdline_n(_: i32, _: usize) -> Option<Vec<String>> {
        None
    }
    pub fn environ(_: i32) -> Option<Vec<String>> {
        None
    }
    pub fn children(_: i32) -> Vec<i32> {
        Vec::new()
    }
    pub fn group_of(_: i32) -> Option<i32> {
        None
    }
    pub fn parent(_: i32) -> Option<i32> {
        None
    }
    pub fn uid(_: i32) -> Option<u32> {
        None
    }
    pub fn name(_: i32) -> Option<String> {
        None
    }
    pub fn tty(_: i32) -> Option<u64> {
        None
    }
    pub fn started(_: i32) -> Option<u64> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_desktop_app_is_told_by_its_name() {
        let argv = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(desktop_argv(&argv(&["/usr/bin/valk-desktop"])));
        assert!(desktop_argv(&argv(&["C:\\Programs\\Valkyrie\\valk-desktop.exe"])) || cfg!(unix));
        assert!(!desktop_argv(&argv(&["/usr/bin/valk", "web"])));
        assert!(!desktop_argv(&argv(&["bash", "valk-desktop"])));
        assert!(!desktop_argv(&[]));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn ancestry_starts_here_and_climbs_to_the_parent() {
        let me = std::process::id() as i32;
        let chain = ancestry(me);
        assert_eq!(chain[0], me);
        // SAFETY: getppid cannot fail.
        let parent = unsafe { libc::getppid() };
        if parent > 1 {
            assert_eq!(chain.get(1), Some(&parent));
        }
        // The same process reads the same start time twice.
        assert!(started(me).is_some());
        assert_eq!(started(me), started(me));
    }

    #[test]
    fn knows_the_remote_bridge_and_who_it_says_runs_it() {
        let who = |a: &[&str]| remote_bridge_argv(&argv(a));
        assert_eq!(who(&["/home/u/.local/bin/valk", "bridge"]), Some(None));
        assert_eq!(who(&["v", "--socket", "/s.sock", "bridge"]), Some(None));
        assert_eq!(
            who(&["valk", "bridge", "--agent", "claude"]),
            Some(Some("claude on another machine".into()))
        );
        // Nothing it says can dress up the label.
        assert_eq!(
            who(&["valk", "bridge", "--agent", "\x1b[2Jme; rm"]),
            Some(Some("2Jmerm on another machine".into()))
        );
        // Only symbols: still an agent, under a name of its own.
        assert_eq!(
            who(&["valk", "bridge", "--agent", "!!"]),
            Some(Some("an agent on another machine".into()))
        );
        // Anything else is no bridge, so it counts as detached.
        assert_eq!(who(&["valk", "bridge", "--agent"]), None);
        assert_eq!(who(&["valk", "bridge", "--human"]), None);
        assert_eq!(who(&["valk", "new", "--", "bridge"]), None);
        assert_eq!(who(&["sh", "bridge"]), None);
        assert_eq!(who(&["valk"]), None);
    }

    /// The bridge's trust rests on telling a root `sshd` from one of the user's
    /// own processes.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn knows_who_a_process_runs_as() {
        let me = std::process::id() as i32;
        // SAFETY: getuid cannot fail.
        assert_eq!(uid(me), Some(unsafe { libc::getuid() }));
        assert_eq!(uid(1), Some(0), "init runs as root");
        assert!(name(1).is_some(), "and its name can be read");
        // This test isn't `valk bridge`, whatever is above it.
        assert_eq!(remote_bridge(me), None);
    }

    #[test]
    fn knows_sshd_running_a_login() {
        assert!(sshd_name("sshd: me@notty"));
        assert!(sshd_name("sshd-session: me@notty"));
        assert!(sshd_name("/usr/sbin/sshd"));
        assert!(sshd_name("sshd-session"));
        assert!(!sshd_name("ssh"));
        assert!(!sshd_name("bash"));
    }

    fn argv(args: &[&str]) -> Vec<String> {
        args.iter().map(|a| a.to_string()).collect()
    }

    #[test]
    fn knows_agents_by_program_or_runtime_script() {
        assert_eq!(agent_of(&argv(&["claude", "-p"])), Some("claude"));
        assert_eq!(agent_of(&argv(&["/usr/bin/codex"])), Some("codex"));
        assert_eq!(
            agent_of(&argv(&[
                "node",
                "/usr/lib/node_modules/@openai/codex/bin/codex.js"
            ])),
            Some("codex")
        );
        assert_eq!(
            agent_of(&argv(&[
                "node",
                "/usr/lib/node_modules/@anthropic-ai/claude-code/cli.js"
            ])),
            Some("claude")
        );
        assert_eq!(agent_of(&argv(&["node", "/srv/app/cli.js"])), None);
        assert_eq!(agent_of(&argv(&["vim", "claude.md"])), None);
        assert_eq!(agent_of(&argv(&["fish"])), None);
        assert_eq!(agent_of(&[]), None);
    }

    /// Set for the copy of this binary that `finds_an_agent_under_a_wrapper` runs.
    #[cfg(unix)]
    const FAKE_AGENT: &str = "VALKYRIE_TEST_FAKE_AGENT";

    /// The fake agent: waits to be found and killed. A no-op in a plain
    /// `--ignored` run.
    #[cfg(unix)]
    #[test]
    #[ignore = "run by finds_an_agent_under_a_wrapper as its fake agent"]
    fn fake_agent() {
        if std::env::var_os(FAKE_AGENT).is_some() {
            std::thread::sleep(std::time::Duration::from_secs(30));
        }
    }

    /// A wrapper script in the foreground, the agent its child: found below it.
    #[cfg(unix)]
    #[test]
    fn finds_an_agent_under_a_wrapper() {
        use std::os::unix::process::CommandExt;
        let dir = std::env::temp_dir().join(format!("valkyrie-fg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // This test binary under the name `claude`, running `fake_agent`, which
        // waits: argv[0] keeps the name it was started by. Not `sleep`: where
        // coreutils is one multicall binary (Ubuntu 26.04), it goes by argv[0] and
        // started as `claude` exits at once.
        let fake = dir.join("claude");
        let _ = std::fs::remove_file(&fake);
        std::os::unix::fs::symlink(std::env::current_exe().unwrap(), &fake).unwrap();
        // `sh -c` in its own group, like a job the shell put in the foreground.
        let mut wrapper = std::process::Command::new("sh")
            .arg("-c")
            .arg(format!(
                "{} --ignored --exact foreground::tests::fake_agent & wait",
                fake.display()
            ))
            .env(FAKE_AGENT, "1")
            .process_group(0)
            .spawn()
            .unwrap();
        let pgrp = wrapper.id() as i32;
        let mut found = None;
        for _ in 0..50 {
            found = agent(pgrp);
            if found.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        // SAFETY: signals the group this test made.
        unsafe { libc::kill(-pgrp, libc::SIGKILL) };
        let _ = wrapper.wait();
        std::fs::remove_dir_all(&dir).unwrap();
        let (name, pid) = found.unwrap();
        assert_eq!(name, "claude");
        assert_ne!(pid, pgrp, "the agent, not its wrapper");
    }
}
