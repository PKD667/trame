//! The debug dump (docs/debug.md): a compile-time, opt-in record of every trame primitive, metadata
//! only. The switch is `--cfg debug_dump`, off by default; every cfg that has to do with the dump
//! lives in this file. A call site is one line naming an op and its arguments, and carries no cfg of
//! its own: with the cfg off, `rec` is an empty `#[inline(always)]` body, so an optimized build
//! removes the call and the computation of its arguments.
//!
//! Recording is one `fetch_add` on the arena's cursor and a 32-byte store: no allocation, no lock,
//! no syscall, never blocking. When the arena fills up, records are only counted, and the dump ends
//! with one DROP record saying how many were dropped.
//!
//! The record layout, the op codes and the header are this module's and docs/debug.md's, and nobody
//! else's: the python readers (check/debug/read.py) are built from that file.

/// The ops the recorder takes (docs/debug.md has the table: what `a` and `b` mean per op). The table
/// is one piece: a build records the ops its call sites reach, and its backend decides which those
/// are, so a const is read in one build and not in another.
#[allow(dead_code)]
pub(crate) mod op {
    pub const STEP_START: u8 = 1;
    pub const STEP_END: u8 = 2;
    pub const SEND: u8 = 3;
    pub const SEND_FULL: u8 = 4;
    pub const RECV_HIT: u8 = 5;
    pub const RECV_MISS: u8 = 6;
    pub const WAIT: u8 = 7;
    pub const WAKE: u8 = 8;
    pub const EDIT: u8 = 9;
    pub const STOP: u8 = 10;
    pub const JOIN: u8 = 11;
    pub const PEER_SEND: u8 = 12;
    pub const PEER_DRAIN: u8 = 13;
    pub const PEER_WAIT: u8 = 14;
    pub const SHARE: u8 = 15;
    pub const RELAY_IN: u8 = 16;
    pub const RELAY_OUT: u8 = 17;
    pub const EPOCH_BUMP: u8 = 18;
    pub const DROP: u8 = 19;
    pub const MARK: u8 = 20;
    /// A leader's send to a worker succeeded or answered `Full`.
    pub const LEADER_SEND: u8 = 21;
    /// A leader's take of a message addressed to it.
    pub const LEADER_RECV: u8 = 22;
    /// A worker panicked and the run aborted.
    pub const PANIC: u8 = 23;
    /// A launch was refused.
    pub const REFUSED: u8 = 24;
    /// The run was deadlocked and was ended for it.
    pub const DEADLOCK: u8 = 25;
    /// A leader edit began holding its target's fields.
    pub const EDIT_HOLD: u8 = 26;
}

/// The one entry point of the recorder: one line at a call site records (op, a, b). Arguments must
/// be plain values; anything that costs (a hash, a route lookup) belongs in a helper of this module,
/// called instead of this at that call site. Empty when `debug_dump` is off.
#[inline(always)]
pub(crate) fn rec(op: u8, a: u64, b: u64) {
    #[cfg(debug_dump)]
    imp::record(op, a, b);
    #[cfg(not(debug_dump))]
    {
        let _ = (op, a, b);
    }
}

/// Whether the dump is recording: the cheap check a hot call site makes before computing anything.
/// False when `debug_dump` is off. A helper of this module checks this itself; a call site that
/// computes more than plain values checks it first. A call site that computes only plain values
/// needs no check: `rec` is empty when the cfg is off.
#[allow(dead_code)] // the call sites that need it exist only in a debug_dump build
#[inline(always)]
pub(crate) fn enabled() -> bool {
    #[cfg(debug_dump)]
    {
        imp::live()
    }
    #[cfg(not(debug_dump))]
    {
        false
    }
}

#[cfg(not(debug_dump))]
mod imp {
    // The whole recorder is off: these exist so call sites compile, and do nothing.

    use crate::backend::Target;
    use crate::vocab::End;

    pub(crate) fn boot(_rank: u32, _host: u32) {}
    #[allow(dead_code)]
    pub(crate) fn spawn_id() {}
    #[allow(dead_code)]
    pub(crate) fn set_agent_id(_id: u8) {}
    pub(crate) fn dump() {}
    #[inline(always)]
    pub(crate) fn check_requested() {}
    #[inline(always)]
    pub(crate) fn sent<_M>(_to: &End, _ty: core::any::TypeId, _answer: &Result<(), crate::io::Full>) {}
    #[inline(always)]
    pub(crate) fn got<_M>(_hit: bool) {}
    #[inline(always)]
    pub(crate) fn waited(_frame: bool, _rooms: u64) {}
    #[inline(always)]
    pub(crate) fn leader_sent<_M>(_to: crate::vocab::WorkerId, _answer: &Result<(), crate::io::Full>) {}
    #[inline(always)]
    pub(crate) fn leader_got<_M>(_hit: bool) {}
    #[inline(always)]
    pub(crate) fn refused(_r: &crate::launch::Refused) {}
    #[inline(always)]
    pub(crate) fn panicked(_worker: Option<usize>) {}
    #[inline(always)]
    pub(crate) fn deadlocked(_worker: Option<usize>, _mask: u64) {}
    #[inline(always)]
    pub(crate) fn edit_hold(_target: &Target) {}
    pub(crate) fn edit(_target: &Target) {}
    pub(crate) fn edit_skipped(_target: &Target) {}
    pub(crate) fn write_manifest(_host: u32, _hosts: u32, _plan: &crate::launch::Plan) {}
}

#[cfg(debug_dump)]
mod imp {
    // The recorder (docs/debug.md). Everything below is built once and then written to by `record`,
    // so the recording path holds no lock, allocates nothing and makes no call into the OS.

    extern crate std;

    use crate::backend::{Backend, Selected, Target};
    use crate::io::Message;
    use crate::launch::Refused;
    use crate::vocab::End;
    use core::alloc::GlobalAlloc;
    use core::cell::Cell;
    use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU8, AtomicU16, AtomicU32, AtomicU64, Ordering};
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::path::PathBuf;
    use std::sync::{Mutex, OnceLock, PoisonError};
    use std::time::{Instant, SystemTime, UNIX_EPOCH};

    /// One record (docs/debug.md): fixed 32 bytes, little-endian in the file. `t` is nanoseconds
    /// since this process's launch; the rest are the op's two words and the process's identity. `op`
    /// is an atomic and is written last (Release) and read first (Acquire), so a dump concurrent
    /// with a record's write sees either op 0 (slot not finished; skipped) or the record whole.
    #[repr(C)]
    pub(super) struct Record {
        t: u64,
        a: u64,
        b: u64,
        rank: u32,
        host: u16,
        agent: u8,
        op: AtomicU8,
    }

    /// The arena, one per process, or null when the process did not boot: `TRAME_DUMP_BYTES` bytes,
    /// 64-aligned, allocated with `std::alloc::System` directly (not the program's `trame::Alloc`,
    /// so the arena is invisible to the domain and to the memory share, CONTRACT.md M8, on purpose).
    static ARENA: AtomicPtr<u8> = AtomicPtr::new(core::ptr::null_mut());
    /// The byte offset of the next record slot. Keeps counting past `LIMIT`, so a full arena has
    /// `NEXT / 32 - LIMIT / 32` overflows.
    static NEXT: AtomicU64 = AtomicU64::new(0);
    /// The first byte offset past the record slots. The arena's last 32 bytes are reserved for the
    /// DROP record of a full arena.
    static LIMIT: AtomicU64 = AtomicU64::new(0);
    /// Records counted after the arena filled.
    static DROPPED: AtomicU64 = AtomicU64::new(0);
    /// The recorder booted: the arena and the statics below are set.
    static LIVE: AtomicBool = AtomicBool::new(false);
    /// SIGUSR1 asked for a dump.
    static REQUEST: AtomicBool = AtomicBool::new(false);
    static RANK: AtomicU32 = AtomicU32::new(0);
    static HOST: AtomicU16 = AtomicU16::new(0);
    /// This process's launch, on the monotonic clock the records count from.
    static T0: OnceLock<Instant> = OnceLock::new();
    /// `T0` as wall-clock nanoseconds since the epoch: the launch id and the header's
    /// alignment field, so files of one run are merged on an approximate wall clock (docs/debug.md).
    static T0_WALL: AtomicU64 = AtomicU64::new(0);
    /// What `TRAME_DUMP_DIR` named, or unset when the process did not boot.
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    /// One dump at a time; dumping is a cold path.
    static WRITE: Mutex<()> = Mutex::new(());
    /// The next agent id of a spawned thread; 0 is the main thread's, so the ids are dense from it.
    static NEXT_AGENT: AtomicU64 = AtomicU64::new(1);

    std::thread_local! {
        /// This thread's agent id (docs/debug.md): one byte per agent of the process.
        static AGENT: Cell<u8> = const { Cell::new(0) };
    }

    /// SIGUSR1 on the targets the backends run on (Linux).
    const SIGUSR1: i32 = 10;

    /// `sigaction(2)`'s struct, as glibc defines it on Linux: the handler, the mask (a 128-byte
    /// `sigset_t`; zeroed, which is `sigemptyset`), the flags and the restorer. Only a plain handler
    /// is installed, so no `SA_SIGINFO` variant is needed.
    #[repr(C)]
    struct SigAction {
        handler: usize,
        mask: [u64; 16],
        flags: i32,
        restorer: usize,
    }

    // SAFETY: the libc item below is declared exactly as glibc and POSIX define it (`sigaction`); nothing
    // here calls it outside that contract (CONTRACT.md M1: no block is shared, the arena is this process's own).
    unsafe extern "C" {
        /// The C library's `sigaction(2)`, linked by `std` on this target. The dump links nothing new.
        fn sigaction(signum: i32, act: *const SigAction, old: *mut SigAction) -> i32;
    }

    /// The SIGUSR1 handler: one atomic store and nothing else, so it is async-signal-safe (no
    /// allocation, no syscall; docs/debug.md).
    // SAFETY: the handler runs with the C ABI and takes one int, as sigaction requires; it only stores into
    // atomics and never allocates (CONTRACT.md M4).
    unsafe extern "C" fn requested(_signum: i32) {
        REQUEST.store(true, Ordering::Relaxed);
    }

    #[inline(always)]
    pub(crate) fn live() -> bool {
        LIVE.load(Ordering::Acquire)
    }

    fn agent_id() -> u8 {
        AGENT.try_with(Cell::get).unwrap_or(0)
    }

    /// Nanoseconds since this process's launch (the monotonic clock: a vDSO read on Linux, no
    /// kernel entry).
    fn elapsed() -> u64 {
        T0.get().map_or(0, |t| u64::try_from(t.elapsed().as_nanos()).unwrap_or(u64::MAX))
    }

    /// The recording path (crate::debug::rec, under the cfg). A full arena counts the record and
    /// writes nothing; the count reaches the file as the DROP record of the last dump.
    #[inline(always)]
    pub(crate) fn record(op: u8, a: u64, b: u64) {
        if !live() {
            return;
        }
        let at = NEXT.fetch_add(32, Ordering::Relaxed) as usize;
        if at >= LIMIT.load(Ordering::Relaxed) as usize {
            DROPPED.fetch_add(1, Ordering::Relaxed);
            return;
        }
        // SAFETY: `at` is below `LIMIT`, so inside the arena, and this slot belongs to this call alone.
        // SAFETY: `at` came from a fetch_add that reserved this 32-byte slot, the arena is live until the process
        // ends and was zeroed at boot, so every field write below lands in valid memory
        // (CONTRACT.md M3: the slot is written once, by its reserver).
        unsafe {
            write_slot(
                ARENA.load(Ordering::Relaxed).add(at) as *mut Record,
                elapsed(),
                a,
                b,
                RANK.load(Ordering::Relaxed),
                HOST.load(Ordering::Relaxed),
                agent_id(),
                op,
            )
        };
    }

    /// Write one record into its slot: the plain fields first, `op` last as one Release store. The
    /// mirror of `read_slot`: a dump's Acquire load that sees op != 0 sees all 31 other bytes whole,
    /// and one that sees 0 skips the slot, so no torn record is ever read or written (docs/debug.md,
    /// Honesty).
    #[inline(always)]
    fn write_slot(p: *mut Record, t: u64, a: u64, b: u64, rank: u32, host: u16, agent: u8, op: u8) {
        // SAFETY: the caller's contract: `p` is an arena slot the call owns, the arena was zeroed at
        // boot so every byte of the slot is valid before the first write, and no other thread writes
        // the slot (CONTRACT.md M3: a slot is written once, by its reserver).
        unsafe {
            core::ptr::addr_of_mut!((*p).t).write(t);
            core::ptr::addr_of_mut!((*p).a).write(a);
            core::ptr::addr_of_mut!((*p).b).write(b);
            core::ptr::addr_of_mut!((*p).rank).write(rank);
            core::ptr::addr_of_mut!((*p).host).write(host);
            core::ptr::addr_of_mut!((*p).agent).write(agent);
            (*core::ptr::addr_of_mut!((*p).op)).store(op, Ordering::Release);
        }
    }

    /// Read one record out of its slot: `op` first as one Acquire load; a zero op (a slot a record
    /// was still writing) returns None and nothing else of the slot is read.
    fn read_slot(arena: *const Record, i: usize) -> Option<Record> {
        // SAFETY: slot `i` is inside the live arena's record slots; the Acquire load of a non-zero op
        // orders the writer's plain field writes before the plain read below, and a slot is never
        // rewritten after (CONTRACT.md M3: written once, by its reserver), so no byte is read while
        // it is being written.
        unsafe {
            if (*arena.add(i)).op.load(Ordering::Acquire) == 0 {
                return None;
            }
            Some(core::ptr::read(arena.add(i)))
        }
    }

    /// `h{host}-r{rank}{suffix}` in `buf` (64 bytes hold every name the dump writes, and the two
    /// numbers in decimal are at most 20 digits): the length. The name is built on the stack, not
    /// with `alloc::format!`, so no allocation happens through the program's allocator (docs/debug.md,
    /// Recording).
    pub(super) fn dump_name(buf: &mut [u8; 64], host: u32, rank: u32, suffix: &[u8]) -> usize {
        buf[0] = b'h';
        let mut n = put_num(buf, 1, u64::from(host));
        buf[n] = b'-';
        buf[n + 1] = b'r';
        n = put_num(buf, n + 2, u64::from(rank));
        buf[n..n + suffix.len()].copy_from_slice(suffix);
        n + suffix.len()
    }

    /// A decimal number into `buf` at `at`; the offset past it.
    fn put_num(buf: &mut [u8], mut at: usize, mut v: u64) -> usize {
        let start = at;
        loop {
            buf[at] = b'0' + (v % 10) as u8;
            at += 1;
            v /= 10;
            if v == 0 {
                break;
            }
        }
        buf[start..at].reverse();
        at
    }

    /// Boot the recorder: read the environment, make the dump directory, allocate the arena, install
    /// the SIGUSR1 handler and start recording. Called once per process by the selected backend, at
    /// its launch. Without `TRAME_DUMP_DIR` the process records nothing: the dump is opt in twice, at
    /// compile time and at run time.
    pub(crate) fn boot(rank: u32, host: u32) {
        if LIVE.load(Ordering::Relaxed) {
            return;
        }
        let Some(dir) = std::env::var_os("TRAME_DUMP_DIR") else {
            return;
        };
        let dir = PathBuf::from(dir);
        // The directory is made here, not only by a launcher: a program that opts in may run standalone.
        if let Err(e) = std::fs::create_dir_all(&dir) {
            std::eprintln!("trame debug: {} not created: {e}", dir.display());
            return;
        }
        // A multiple of 32, at least 4096: LIMIT = bytes - 32 is then a multiple of 32, so the
        // reserved slot at LIMIT is aligned like the record slots, and every record slot of 32 bytes
        // fits whole.
        let bytes = bytes_setting() & !31;
        // The arena is never freed: the process ends with it.
        let Ok(layout) = core::alloc::Layout::from_size_align(bytes, 64) else { return };
        // SAFETY: `layout` has non-zero size (bytes >= 4096). Allocated with `System` directly, so
        // the program's `trame::Alloc` does not route it into a domain and it counts towards no
        // worker's share (CONTRACT.md M8; docs/debug.md).
        // SAFETY: the layout is the arena itself (a fixed size, an alignment that `Record` satisfies), the pointer
        // is checked for null, and the block is never freed, so it outlives every record written into it.
        // The arena is deliberately outside the domain and outside a worker's share (INTERFACE.md 6; docs/debug.md).
        // Zeroed, so a concurrent dump (SIGUSR1) reads an unwritten slot as all zero, op 0, which it
        // skips: no uninitialized byte is ever read.
        let arena = unsafe { std::alloc::System.alloc_zeroed(layout) };
        if arena.is_null() {
            return;
        }
        if DIR.set(dir).is_err() {
            return;
        }
        let _ = T0.set(Instant::now());
        let wall =
            SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX));
        T0_WALL.store(wall, Ordering::Relaxed);
        RANK.store(rank, Ordering::Relaxed);
        HOST.store((host & 0xffff) as u16, Ordering::Relaxed);
        LIMIT.store(bytes as u64 - 32, Ordering::Relaxed);
        ARENA.store(arena, Ordering::Relaxed);
        // SAFETY: `SigAction` is plain data (integers and an array of them), so all-zero bytes are a
        // valid value: the zeroed mask is sigemptyset (CONTRACT.md M3: plain data, no invariant).
        let mut act: SigAction = unsafe { core::mem::zeroed() };
        act.handler = requested as *const () as usize;
        // No SA_RESTART: a SIGUSR1 that lands while a futex wait or another syscall sleeps
        // interrupts it with EINTR at once, so the dump is prompt (docs/debug.md).
        act.flags = 0;
        // SAFETY: `act` is a valid `struct sigaction` as glibc defines it (the zeroed mask is
        // sigemptyset, the handler is a plain C function, so no SA_SIGINFO), `old` is not taken, and
        // this runs once at boot, before any other thread of the process records.
        // SAFETY: the handler writes only the REQUEST atomic and never allocates (CONTRACT.md M4),
        // and the arena's slots it may observe are zeroed or whole (CONTRACT.md M3).
        if unsafe { sigaction(SIGUSR1, &act, core::ptr::null_mut()) } != 0 {
            std::eprintln!("trame debug: sigaction(SIGUSR1) failed; this process dumps only at join");
        }
        LIVE.store(true, Ordering::Release);
    }

    /// What `TRAME_DUMP_BYTES` named, or the default of 256 MiB; unreadable or absurd values take
    /// the default or the nearest sane bound.
    fn bytes_setting() -> usize {
        const DEFAULT: usize = 256 << 20;
        let from_env = std::env::var("TRAME_DUMP_BYTES").ok().and_then(|v| v.parse::<usize>().ok());
        from_env.unwrap_or(DEFAULT).clamp(4096, (isize::MAX as usize) - 64)
    }

    /// Set this thread's agent id (docs/debug.md): the call sites that spawn threads name one
    /// thread at a time — `agent k+1` is always the backend's worker `k`, however the threads' starts
    /// race — and the main thread keeps 0 without a call.
    #[allow(dead_code)] // used by single-process backends with deterministic worker thread ids
    pub(crate) fn set_agent_id(id: u8) {
        let _ = AGENT.try_with(|c| c.set(id));
    }

    /// Give this spawned thread the next agent id; the main thread keeps 0. Later than the 255th
    /// thread of a process they share 255 (docs/debug.md). A backend whose threads are all the same
    /// kind prefers `set_agent_id` with a deterministic id.
    #[allow(dead_code)] // used by the peer backend's runner, not by every backend
    pub(crate) fn spawn_id() {
        let id = NEXT_AGENT.fetch_add(1, Ordering::Relaxed).min(255);
        let _ = AGENT.try_with(|c| c.set(id as u8));
    }

    /// One record as the file holds it: fixed 32 bytes, little-endian (docs/debug.md).
    fn record_bytes(r: &Record) -> [u8; 32] {
        let mut b = [0u8; 32];
        b[0..8].copy_from_slice(&r.t.to_le_bytes());
        b[8..16].copy_from_slice(&r.a.to_le_bytes());
        b[16..24].copy_from_slice(&r.b.to_le_bytes());
        b[24..28].copy_from_slice(&r.rank.to_le_bytes());
        b[28..30].copy_from_slice(&r.host.to_le_bytes());
        b[30] = r.agent;
        b[31] = r.op.load(Ordering::Relaxed);
        b
    }

    /// One fixed stack buffer written through: `put` appends and flushes to the file when full, so
    /// writes of any length cost no allocation through the program's allocator (docs/debug.md). A
    /// dump or a manifest that answers false has written nothing it does not name in a message.
    struct Stack<'f> {
        file: &'f mut std::fs::File,
        buf: [u8; 4096],
        n: usize,
    }

    impl Stack<'_> {
        fn put(&mut self, mut s: &[u8]) -> bool {
            use std::io::Write as _;
            while !s.is_empty() {
                if self.n == self.buf.len() && self.file.write_all(&self.buf).is_err() {
                    return false;
                }
                if self.n == self.buf.len() {
                    self.n = 0;
                }
                let k = s.len().min(self.buf.len() - self.n);
                self.buf[self.n..self.n + k].copy_from_slice(&s[..k]);
                self.n += k;
                s = &s[k..];
            }
            true
        }

        /// A u64 in decimal.
        fn num(&mut self, v: u64) -> bool {
            let mut d = [0u8; 20];
            let mut i = d.len();
            let mut v = v;
            loop {
                i -= 1;
                d[i] = b'0' + (v % 10) as u8;
                v /= 10;
                if v == 0 {
                    break;
                }
            }
            self.put(&d[i..])
        }

        /// A JSON string: quoted, with `"`, `\` and the control characters escaped.
        fn str(&mut self, s: &str) -> bool {
            if !self.put(b"\"") {
                return false;
            }
            for c in s.chars() {
                match c {
                    '"' | '\\' => {
                        let mut e = [0u8; 4];
                        if !self.put(b"\\") || !self.put(c.encode_utf8(&mut e).as_bytes()) {
                            return false;
                        }
                    }
                    c if (c as u32) < 0x20 => {
                        let hex = b"0123456789abcdef";
                        let e =
                            [b'\\', b'u', b'0', b'0', hex[(c as u32 >> 4) as usize], hex[(c as u32 & 0xf) as usize]];
                        if !self.put(&e) {
                            return false;
                        }
                    }
                    c => {
                        let mut e = [0u8; 4];
                        if !self.put(c.encode_utf8(&mut e).as_bytes()) {
                            return false;
                        }
                    }
                }
            }
            self.put(b"\"")
        }

        fn finish(&mut self) -> bool {
            use std::io::Write as _;
            self.file.write_all(&self.buf[..self.n]).is_ok()
        }
    }

    /// Write `h{host}-r{rank}.dump` in `TRAME_DUMP_DIR` (atomically, through a `.tmp` and a rename):
    /// the header (docs/debug.md), the records the arena holds, and, when records were dropped, one
    /// DROP record with their count. Written straight from the arena through one fixed stack buffer:
    /// nothing is allocated through the program's allocator, so a dump works even while the run is
    /// out of memory or the domain is full. Full and partial dumps overwrite the same file, so the
    /// last dump of a process is what stays; the recorder keeps recording between dumps.
    pub(crate) fn dump() {
        if !LIVE.load(Ordering::Relaxed) {
            return;
        }
        let _w = WRITE.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(dir) = DIR.get() else {
            return;
        };
        let arena = ARENA.load(Ordering::Relaxed) as *const Record;
        let limit = LIMIT.load(Ordering::Relaxed) as usize;
        let count = (NEXT.load(Ordering::Relaxed) as usize / 32).min(limit / 32);
        let dropped = DROPPED.load(Ordering::Relaxed);
        if dropped > 0 {
            // SAFETY: the arena's last slot, reserved by `LIMIT` and written by dumps alone
            // (CONTRACT.md M3: written once, by the dumps, under the WRITE lock).
            let last = unsafe { arena.add(limit / 32) as *mut Record };
            write_slot(
                last,
                elapsed(),
                dropped,
                0,
                RANK.load(Ordering::Relaxed),
                HOST.load(Ordering::Relaxed),
                u8::MAX,
                crate::debug::op::DROP,
            );
        }
        // A slot another thread is writing now is caught with op 0 and skipped, and only `valid`
        // slots below `count` are written, so the header's count is what the file holds
        // (docs/debug.md, honesty). A slot that becomes written between the count and the write is
        // left to the next dump.
        let mut valid = usize::from(dropped > 0);
        for i in 0..count {
            if read_slot(arena, i).is_some() {
                valid += 1;
            }
        }
        let rank = RANK.load(Ordering::Relaxed);
        let host = HOST.load(Ordering::Relaxed);
        // The file names are formatted into fixed stack buffers (docs/debug.md, Recording): no
        // allocation through the program's allocator, so a dump works even while the run is out of
        // memory or the domain is full.
        let mut name = [0u8; 64];
        let n = dump_name(&mut name, u32::from(host), rank, b".dump");
        let path = dir.join(OsStr::from_bytes(&name[..n]));
        let n = dump_name(&mut name, u32::from(host), rank, b".dump.tmp");
        let tmp = dir.join(OsStr::from_bytes(&name[..n]));
        let written = (|| -> std::io::Result<()> {
            let mut file = std::fs::File::create(&tmp)?;
            let mut s = Stack { file: &mut file, buf: [0u8; 4096], n: 0 };
            let mut head = [0u8; 52];
            head[0..8].copy_from_slice(b"TRAMEDMP");
            head[8..12].copy_from_slice(&1u32.to_le_bytes());
            head[12..14].copy_from_slice(&host.to_le_bytes());
            head[14..16].copy_from_slice(&(rank as u16).to_le_bytes());
            head[16..24].copy_from_slice(&T0_WALL.load(Ordering::Relaxed).to_le_bytes());
            head[24..32].copy_from_slice(&(limit as u64 + 32).to_le_bytes());
            head[32..36].copy_from_slice(&32u32.to_le_bytes());
            head[36..44].copy_from_slice(&(valid as u64).to_le_bytes());
            head[44..52].copy_from_slice(&T0_WALL.load(Ordering::Relaxed).to_le_bytes());
            if !s.put(&head) {
                return Err(std::io::Error::other("trame debug: the header did not fit"));
            }
            let mut left = valid - usize::from(dropped > 0);
            for i in 0..count {
                if left == 0 {
                    break;
                }
                // A slot caught mid-write reads op 0 here too and is skipped (read_slot reads
                // nothing else of it).
                let Some(r) = read_slot(arena, i) else { continue };
                if !s.put(&record_bytes(&r)) {
                    return Err(std::io::Error::other("trame debug: a record did not fit"));
                }
                left -= 1;
            }
            if dropped > 0 {
                // The DROP record: the arena's reserved last slot, written by the dumps alone, and
                // written above in this same dump when records were dropped.
                if let Some(r) = read_slot(arena, limit / 32) {
                    if !s.put(&record_bytes(&r)) {
                        return Err(std::io::Error::other("trame debug: the DROP record did not fit"));
                    }
                }
            }
            if !s.finish() {
                return Err(std::io::Error::other("trame debug: the tail did not fit"));
            }
            Ok(())
        })();
        match written {
            Ok(()) => {
                if let Err(e) = std::fs::rename(&tmp, &path) {
                    std::eprintln!("trame debug: {} not renamed: {e}", path.display());
                }
            }
            Err(e) => {
                std::eprintln!("trame debug: {} not written: {e}", path.display());
                let _ = std::fs::remove_file(&tmp);
            }
        }
    }

    /// `manifest-h{host}.json` in `buf`, or with the `.tmp` suffix; the length.
    pub(super) fn manifest_name(buf: &mut [u8; 64], host: u32, suffix: &[u8]) -> usize {
        const PRE: &[u8] = b"manifest-h";
        const EXT: &[u8] = b".json";
        buf[..PRE.len()].copy_from_slice(PRE);
        let n = put_num(buf, PRE.len(), u64::from(host));
        buf[n..n + EXT.len()].copy_from_slice(EXT);
        let n = n + EXT.len();
        buf[n..n + suffix.len()].copy_from_slice(suffix);
        n + suffix.len()
    }

    /// The agents' cheap poll (docs/debug.md): the SIGUSR1 handler only sets its flag, and an agent
    /// loop that passes here writes the dump when the flag is set. A plain load when it is not.
    #[inline(always)]
    pub(crate) fn check_requested() {
        if REQUEST.load(Ordering::Relaxed) && REQUEST.swap(false, Ordering::AcqRel) {
            dump();
        }
    }

    /// A worker's send, as the surface knows it (io.rs `send`): the tag of the message type `M` in
    /// hand, the route as `Backend::worker_route` numbers it (the same number `.room` waits on),
    /// and the answer. A full send records SEND_FULL, not SEND.
    #[inline(always)]
    pub(crate) fn sent<M: Message>(to: &End, ty: core::any::TypeId, answer: &Result<(), crate::io::Full>) {
        if !live() {
            return;
        }
        let rid = Selected::worker_route(*to, ty).map_or(u64::MAX, |r| r as u64);
        let op = if answer.is_ok() { crate::debug::op::SEND } else { crate::debug::op::SEND_FULL };
        record(op, crate::io::tag::<M>(), rid);
    }

    /// A worker's recv of a message of type `M`: a hit took a frame, and its incoming route is
    /// numbered by `Backend::worker_incoming` (the receive-side counterpart of `worker_route`); a
    /// miss found none.
    #[inline(always)]
    pub(crate) fn got<M: Message>(hit: bool) {
        if !live() {
            return;
        }
        if hit {
            let rid = Selected::worker_incoming(core::any::TypeId::of::<M>()).map_or(u64::MAX, |r| r as u64);
            record(crate::debug::op::RECV_HIT, crate::io::tag::<M>(), rid);
        } else {
            record(crate::debug::op::RECV_MISS, crate::io::tag::<M>(), 0);
        }
    }

    /// A step's wait (worker.rs `agent`, after its STEP_END): `frame` says the step waits for a
    /// frame, `rooms` is the mask of routes it waits on. `a` names the kind: 0 wait(∅), 1 frame,
    /// 2 room, 3 frame and room; `b` is the room mask. The step idles right after this record, so
    /// WAIT -> WAKE (or WAIT -> STEP_START) is the wait itself.
    #[inline(always)]
    pub(crate) fn waited(frame: bool, rooms: u64) {
        if !live() {
            return;
        }
        let a = u64::from(frame) | u64::from(rooms != 0) << 1;
        record(crate::debug::op::WAIT, a, rooms);
    }

    /// A leader's send to a worker (run.rs `send`): the tag of the payload type `M`, the worker's
    /// index with bit 32 set when the send answered `Full`.
    #[inline(always)]
    pub(crate) fn leader_sent<M: Message>(to: crate::vocab::WorkerId, answer: &Result<(), crate::io::Full>) {
        if !live() {
            return;
        }
        let full = u64::from(answer.is_err()) << 32;
        record(crate::debug::op::LEADER_SEND, crate::io::tag::<M>(), u64::from(to.0) | full);
    }

    /// A leader's take of a message of type `M` (run.rs `recv`): the tag of the payload type, and
    /// whether a frame was there.
    #[inline(always)]
    pub(crate) fn leader_got<M: Message>(hit: bool) {
        if !live() {
            return;
        }
        record(crate::debug::op::LEADER_RECV, crate::io::tag::<M>(), u64::from(hit));
    }

    /// A launch that was refused (topology.rs `launch`), with the refusal's kind in `a` (1..=11, in
    /// `Refused`'s order) and the worker it names, when it names one, in `b`.
    pub(crate) fn refused(r: &Refused) {
        if !live() {
            return;
        }
        let (code, detail) = match r {
            Refused::UnknownWorker(w) => (1, u64::from(w.0)),
            Refused::Duplicate { .. } => (2, 0),
            Refused::ZeroCapacity { .. } => (3, 0),
            Refused::TwoOwners { worker, .. } => (4, u64::from(worker.0)),
            Refused::PoolType { worker, .. } => (5, u64::from(worker.0)),
            Refused::Alloc => (6, 0),
            Refused::Share { worker, .. } => (7, u64::from(worker.0)),
            Refused::PoolUnset => (8, 0),
            Refused::Unset { worker } => (9, u64::from(worker.0)),
            Refused::CpuFeature { .. } => (10, 0),
            Refused::Backend { .. } => (11, 0),
        };
        record(crate::debug::op::REFUSED, code, detail);
    }

    /// A worker panicked and the run aborted (a backend's abort path): `worker` is the worker's
    /// index when the aborting side knows it.
    #[inline(always)]
    pub(crate) fn panicked(worker: Option<usize>) {
        if !live() {
            return;
        }
        record(crate::debug::op::PANIC, worker.map_or(u64::MAX, |w| w as u64), 0);
    }

    /// A run was deadlocked and was ended for it (INTERFACE.md 5, Deadlock): `worker` is the
    /// worker's index when the side that declared it knows one, `mask` the steps it waited on.
    #[inline(always)]
    pub(crate) fn deadlocked(worker: Option<usize>, mask: u64) {
        if !live() {
            return;
        }
        record(crate::debug::op::DEADLOCK, worker.map_or(u64::MAX, |w| w as u64), mask);
    }

    /// A leader edit began holding its target's fields (run.rs `edit`, before the backend's
    /// `leader_edit`): EDIT_HOLD -> EDIT is the time the hold took to get.
    #[inline(always)]
    pub(crate) fn edit_hold(target: &Target) {
        if !live() {
            return;
        }
        match target {
            Target::Worker(w) => record(crate::debug::op::EDIT_HOLD, 1, *w as u64),
            Target::Pool => record(crate::debug::op::EDIT_HOLD, 2, 0),
        }
    }

    /// A leader's edit of a worker (a=1, its index) or of the pool (a=2) (run.rs `edit`), written
    /// after the edit's function and still holding the fields.
    pub(crate) fn edit(target: &Target) {
        if !live() {
            return;
        }
        match target {
            Target::Worker(w) => record(crate::debug::op::EDIT, 1, *w as u64),
            Target::Pool => record(crate::debug::op::EDIT, 2, 0),
        }
    }

    /// An edit whose function did not run, the worker already having a result (a=3, its index):
    /// it closes the EDIT_HOLD, and asserts nothing about the steps then running.
    pub(crate) fn edit_skipped(target: &Target) {
        if !live() {
            return;
        }
        match target {
            Target::Worker(w) => record(crate::debug::op::EDIT, 3, *w as u64),
            Target::Pool => record(crate::debug::op::EDIT, 3, u64::MAX),
        }
    }

    /// Write `manifest-h{host}.json` in `TRAME_DUMP_DIR` (atomically, through a `.tmp` and a
    /// rename): the host's view of the plan, as symbol and topology data a dump's reader joins with
    /// the records (docs/debug.md). The host's leader writes it at launch, before any worker starts.
    /// Straight through one `Stack`: no allocation through the program's allocator.
    pub(crate) fn write_manifest(host: u32, hosts: u32, plan: &crate::launch::Plan) {
        if !live() {
            return;
        }
        let Some(dir) = DIR.get() else {
            return;
        };
        // Stack-built names, like the dump file's (docs/debug.md, Recording).
        let mut name = [0u8; 64];
        let n = manifest_name(&mut name, host, b"");
        let path = dir.join(OsStr::from_bytes(&name[..n]));
        let n = manifest_name(&mut name, host, b".tmp");
        let tmp = dir.join(OsStr::from_bytes(&name[..n]));
        let Ok(mut file) = std::fs::File::create(&tmp) else {
            std::eprintln!("trame debug: {} not written", path.display());
            return;
        };
        let mut s = Stack { file: &mut file, buf: [0u8; 4096], n: 0 };
        let ok = manifest(&mut s, host, hosts, plan) && s.finish();
        drop(s);
        if ok {
            if let Err(e) = std::fs::rename(&tmp, &path) {
                std::eprintln!("trame debug: {} not renamed: {e}", path.display());
            }
        } else {
            std::eprintln!("trame debug: {} not written", path.display());
            let _ = std::fs::remove_file(&tmp);
        }
    }

    /// The manifest's body: the plan's workers (their state types, steps and stop) and routes (their
    /// ends, tags and kinds), as one JSON object (docs/debug.md). A worker end of this host is
    /// `w{k}`; a worker end of host `h` is `h{h}:w{k}`; the leader is `Leader`. `from_out_idx` and
    /// `to_in_idx` are a route's index among the named end's outgoing (incoming) routes in plan
    /// order, for the host's own workers, and `null` for every other end.
    fn manifest(s: &mut Stack, host: u32, hosts: u32, plan: &crate::launch::Plan) -> bool {
        // A worker end of this host: the plan names the host's own workers HERE, and an end may also
        // name this host by its number (a plan of another host, or a mixed one).
        let local = |e: End| matches!(e, End::Worker(w) if w.1 == crate::vocab::HERE || w.1 == host);
        let end = |s: &mut Stack, e: End| match e {
            End::Leader => s.put(b"\"Leader\""),
            End::Worker(w) if w.1 == crate::vocab::HERE || w.1 == host => {
                s.put(b"\"w") && s.num(u64::from(w.0)) && s.put(b"\"")
            }
            End::Worker(w) => {
                s.put(b"\"h") && s.num(u64::from(w.1)) && s.put(b":w") && s.num(u64::from(w.0)) && s.put(b"\"")
            }
        };
        let out_index = |s: &mut Stack, e: End, i: usize| {
            if local(e) {
                s.num(plan.routes[..i].iter().filter(|q| q.from == e).count() as u64)
            } else {
                s.put(b"null")
            }
        };
        let in_index = |s: &mut Stack, e: End, i: usize| {
            if local(e) { s.num(plan.routes[..i].iter().filter(|q| q.to == e).count() as u64) } else { s.put(b"null") }
        };
        s.put(b"{\"version\":1,\"host\":")
            && s.num(u64::from(host))
            && s.put(b",\"hosts\":")
            && s.num(u64::from(hosts))
            && s.put(b",\"pool\":")
            && s.str(plan.pool_name)
            && s.put(b",\"workers\":[")
            && plan.workers.iter().enumerate().all(|(k, w)| {
                (k == 0 || s.put(b","))
                    && s.put(b"{\"id\":")
                    && s.num(k as u64)
                    && s.put(b",\"state\":")
                    && s.str(w.state_name())
                    && s.put(b",\"steps\":[")
                    && w.steps().iter().enumerate().all(|(i, st)| (i == 0 || s.put(b",")) && s.str(st.name))
                    && s.put(b"],\"step_info\":[")
                    && w.steps().iter().enumerate().all(|(i, st)| {
                        (i == 0 || s.put(b","))
                            && s.put(b"{\"name\":")
                            && s.str(st.name)
                            && s.put(b",\"reads\":")
                            && s.num(st.reads)
                            && s.put(b",\"writes\":")
                            && s.num(st.writes)
                            && s.put(b"}")
                    })
                    && s.put(b"],\"has_stop\":")
                    && s.put(if w.has_stop() { b"true" } else { b"false" })
                    && s.put(b"}")
            })
            && s.put(b"],\"routes\":[")
            && plan.routes.iter().enumerate().all(|(i, r)| {
                (i == 0 || s.put(b","))
                    && s.put(b"{\"id\":")
                    && s.num(i as u64)
                    && s.put(b",\"from\":")
                    && end(s, r.from)
                    && s.put(b",\"to\":")
                    && end(s, r.to)
                    && s.put(b",\"tag\":")
                    && s.num(r.payload_tag)
                    && s.put(b",\"type\":")
                    && s.str(r.name)
                    && s.put(b",\"size\":")
                    && s.num(r.size as u64)
                    && s.put(b",\"cap\":")
                    && s.num(r.cap as u64)
                    && s.put(b",\"lossy\":")
                    && s.put(if r.lossy { b"true" } else { b"false" })
                    && s.put(b",\"from_out_idx\":")
                    && out_index(s, r.from, i)
                    && s.put(b",\"to_in_idx\":")
                    && in_index(s, r.to, i)
                    && s.put(b"}")
            })
            && s.put(b"]}")
    }
}

pub(crate) use imp::*;

#[cfg(all(test, debug_dump))]
mod tests {
    use super::imp::{dump_name, manifest_name};

    #[test]
    fn stack_filenames_contain_no_nul_bytes() {
        let mut buf = [0u8; 64];
        let n = dump_name(&mut buf, 0, 0, b".dump");
        assert_eq!(&buf[..n], b"h0-r0.dump");
        let n = dump_name(&mut buf, 12, 345, b".dump.tmp");
        assert_eq!(&buf[..n], b"h12-r345.dump.tmp");
        let n = manifest_name(&mut buf, 0, b"");
        assert_eq!(&buf[..n], b"manifest-h0.json");
        let n = manifest_name(&mut buf, 7, b".tmp");
        assert_eq!(&buf[..n], b"manifest-h7.json.tmp");
    }
}
