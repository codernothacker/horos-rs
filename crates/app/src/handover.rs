//! One program for each library: a second start gives its paths to the program that is
//! running, which comes to the front, and ends.
//!
//! The two talk through a named pipe that only the same user can open. What comes in is not
//! trusted all the same: it can only be a limited number of complete paths, and what is there
//! goes through the import like everything else. A link, which is of kind 2, is asked about.
//!
//! The request is `VIEWER1\n`, the number of paths, and for each its kind, its length in bytes
//! and the bytes. The answer is one byte. Numbers have four bytes, the last ones first.

use eframe::egui::{Context, ViewportId};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use transport::{Address, Listener, connect};

const MAGIC: &[u8; 8] = b"VIEWER1\n";
/// More than a command line of Windows can hold.
const MOST_PATHS: usize = 1000;
const MOST_BYTES: usize = 256 << 10;
/// The longest path of Windows.
const LONGEST: usize = 32_767 * 2;
const LONGEST_LINK: usize = 4096;
/// The other program answers from a thread of its own, also while it is busy.
const ANSWER: Duration = Duration::from_secs(5);
/// How long two programs that start at the same moment sort out which one stays.
const SORT_OUT: Duration = Duration::from_secs(5);
/// Requests at the same time, for example when somebody opens many files at once.
const MOST_GUESTS: usize = 8;

const TAKEN: u8 = 1;
const NOT_NOW: u8 = 2;

/// Complete paths from the command line of another start.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Paths {
    /// To be imported and shown.
    pub open: Vec<PathBuf>,
    pub import: Vec<PathBuf>,
    /// The address of a link, as Windows gave it.
    pub link: Option<String>,
}

impl Paths {
    /// `None` when that is more than one request can hold.
    fn to_bytes(&self) -> Option<Vec<u8>> {
        let mut bytes = MAGIC.to_vec();
        let all = self.open.iter().map(|p| (0, p));
        let all: Vec<_> = all.chain(self.import.iter().map(|p| (1, p))).collect();
        let number = all.len() + usize::from(self.link.is_some());
        bytes.extend((number as u32).to_le_bytes());
        for (kind, path) in &all {
            let path = transport::to_bytes(path);
            if path.len() > LONGEST {
                return None;
            }
            bytes.push(*kind);
            bytes.extend((path.len() as u32).to_le_bytes());
            bytes.extend(path);
        }
        if let Some(link) = &self.link {
            if link.len() > LONGEST_LINK {
                return None;
            }
            bytes.push(2);
            bytes.extend((link.len() as u32).to_le_bytes());
            bytes.extend(link.as_bytes());
        }
        (all.len() <= MOST_PATHS && bytes.len() <= MOST_BYTES).then_some(bytes)
    }

    /// Reads a request. Nothing of it is used when any part is wrong.
    fn read(from: impl Read) -> Option<Self> {
        let mut from = from.take(MOST_BYTES as u64);
        let mut magic = [0; 8];
        from.read_exact(&mut magic).ok()?;
        let number = read_number(&mut from)?;
        if &magic != MAGIC || number > MOST_PATHS {
            return None;
        }
        let mut paths = Self::default();
        for _ in 0..number {
            let mut kind = [0];
            from.read_exact(&mut kind).ok()?;
            let length = read_number(&mut from).filter(|n| *n <= LONGEST)?;
            let mut bytes = vec![0; length];
            from.read_exact(&mut bytes).ok()?;
            if kind == [2] {
                let link = String::from_utf8(bytes).ok()?;
                if link.len() > LONGEST_LINK || paths.link.replace(link).is_some() {
                    return None;
                }
                continue;
            }
            let path = transport::from_bytes(&bytes).filter(|p| is_usable(p))?;
            match kind {
                [0] => paths.open.push(path),
                [1] => paths.import.push(path),
                _ => return None,
            }
        }
        Some(paths)
    }
}

fn read_number(from: &mut impl Read) -> Option<usize> {
    let mut bytes = [0; 4];
    from.read_exact(&mut bytes).ok()?;
    usize::try_from(u32::from_le_bytes(bytes)).ok()
}

/// The path of a file or folder, from the root on.
fn is_usable(path: &Path) -> bool {
    let bytes = path.as_os_str().as_encoded_bytes();
    path.is_absolute() && !bytes.contains(&0) && !transport::is_device(path)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Reply {
    Taken,
    /// It is about to end, or does not answer.
    NotNow,
    Nobody,
}

/// Gives the paths to the program that has this library open, and lets it come to the front.
fn send(address: &Address, paths: &Paths) -> Result<Reply, String> {
    let request = paths.to_bytes();
    let address = address.clone();
    let (sender, answer) = channel();
    let asking = std::thread::Builder::new().name("handover".into());
    let asking = asking.spawn(move || {
        // Whether somebody is there comes first: without that, any number of paths is fine.
        let Ok(mut stream) = connect(&address) else {
            return drop(sender.send(Ok(Reply::Nobody)));
        };
        let Some(request) = request else {
            let text = "These are too many files at once. Open their folder instead.";
            return drop(sender.send(Err(text.into())));
        };
        let mut byte = [0];
        let done = stream.write_all(&request).and_then(|()| stream.flush());
        let done = done.and_then(|()| stream.read_exact(&mut byte));
        let _ = sender.send(Ok(match done {
            Ok(()) if byte == [TAKEN] => Reply::Taken,
            _ => Reply::NotNow,
        }));
    });
    match asking {
        Ok(_) => answer.recv_timeout(ANSWER).unwrap_or(Ok(Reply::NotNow)),
        Err(_) => Ok(Reply::NotNow),
    }
}

pub enum Start {
    /// Another program has taken the paths.
    HandedOver,
    /// This one goes on, and hears of others through this.
    Alone(Option<Desk>),
}

/// Before the first window is made. Explorer starts one program for each selected file, all at
/// the same moment, so the name is taken before anything that needs time.
pub fn begin(library: &Path, paths: &Paths) -> Result<Start, String> {
    let complete = |paths: &[PathBuf]| -> Result<Vec<PathBuf>, String> {
        let paths = paths.iter().map(std::path::absolute);
        let paths = paths.collect::<io::Result<_>>();
        paths.map_err(|_| "This is not the name of a file or folder.".into())
    };
    let paths = Paths {
        open: complete(&paths.open)?,
        import: complete(&paths.import)?,
        link: paths.link.clone(),
    };
    let Some(address) = Address::of(library) else {
        return Ok(Start::Alone(None));
    };
    let began = Instant::now();
    while began.elapsed() < SORT_OUT {
        match send(&address, &paths)? {
            Reply::Taken => return Ok(Start::HandedOver),
            Reply::NotNow => break,
            Reply::Nobody => {}
        }
        if let Ok(listener) = Listener::open(&address) {
            let desk = Desk::open(move |_| Some(listener));
            return Ok(Start::Alone(desk.ok()));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(Start::Alone(Desk::wait(library)))
}

/// Takes requests from now on.
pub struct Desk {
    pub inbox: Receiver<Paths>,
    closed: Arc<AtomicBool>,
    /// Is woken when something arrives.
    ctx: Arc<OnceLock<Context>>,
}

impl Desk {
    /// Does not ask whether another program is there. Takes its place when it has ended.
    pub fn wait(library: &Path) -> Option<Self> {
        let address = Address::of(library)?;
        let desk = Self::open(move |closed| {
            while !closed.load(Ordering::Acquire) {
                if let Ok(listener) = Listener::open(&address) {
                    return Some(listener);
                }
                std::thread::sleep(Duration::from_millis(500));
            }
            None
        });
        desk.ok()
    }

    fn open(
        listener: impl FnOnce(&AtomicBool) -> Option<Listener> + Send + 'static,
    ) -> io::Result<Self> {
        let (closed, ctx) = (Arc::new(AtomicBool::new(false)), Arc::default());
        let (sender, inbox) = channel();
        let (ended, wake) = (Arc::clone(&closed), Arc::clone(&ctx));
        let listening = std::thread::Builder::new().name("handover".into());
        listening.spawn(move || {
            if let Some(listener) = listener(&ended) {
                listen(listener, &sender, &wake, &ended);
            }
        })?;
        Ok(Self { inbox, closed, ctx })
    }

    pub fn wakes(&self, ctx: &Context) {
        let _ = self.ctx.set(ctx.clone());
    }

    /// The program ends. Others that start now wait for the library.
    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        self.close();
    }
}

fn listen(
    mut listener: Listener,
    sender: &Sender<Paths>,
    ctx: &Arc<OnceLock<Context>>,
    closed: &Arc<AtomicBool>,
) {
    let guests = Arc::new(AtomicUsize::new(0));
    while !closed.load(Ordering::Acquire) {
        while guests.load(Ordering::Acquire) >= MOST_GUESTS {
            std::thread::sleep(Duration::from_millis(20));
        }
        let Ok(mut stream) = listener.accept() else {
            std::thread::sleep(Duration::from_millis(200));
            continue;
        };
        guests.fetch_add(1, Ordering::AcqRel);
        let guest = Guest(Arc::clone(&guests));
        let (sender, ctx, closed) = (sender.clone(), Arc::clone(ctx), Arc::clone(closed));
        let answering = std::thread::Builder::new().name("handover-guest".into());
        let _ = answering.spawn(move || {
            let _guest = guest;
            let paths = Paths::read(&mut stream).filter(|_| !closed.load(Ordering::Acquire));
            let taken = paths.is_some_and(|p| sender.send(p).is_ok());
            if let Some(ctx) = ctx.get() {
                ctx.request_repaint_of(ViewportId::ROOT);
            }
            let _ = stream.write_all(&[if taken { TAKEN } else { NOT_NOW }]);
            transport::finish(&mut stream);
        });
    }
}

struct Guest(Arc<AtomicUsize>);

impl Drop for Guest {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// The same for the same text in every version of the program.
fn hash(text: &[u8]) -> u64 {
    // FNV-1a.
    text.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// A socket in the folder for temporary files, which belongs to the user on macOS. For the
/// development of the program.
#[cfg(unix)]
mod transport {
    use super::*;
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};

    #[derive(Clone)]
    pub struct Address(PathBuf);

    impl Address {
        /// None when the folder does not exist, so that nobody can have it open.
        pub fn of(library: &Path) -> Option<Self> {
            let folder = library.canonicalize().ok()?;
            let hash = hash(folder.as_os_str().as_bytes());
            Some(Self(
                std::env::temp_dir().join(format!("viewer-{hash:016x}.sock")),
            ))
        }
    }

    pub struct Listener(UnixListener);

    impl Listener {
        pub fn open(address: &Address) -> io::Result<Self> {
            if UnixStream::connect(&address.0).is_ok() {
                return Err(io::ErrorKind::AddrInUse.into());
            }
            // Left behind by a program that has ended.
            let _ = std::fs::remove_file(&address.0);
            let listener = UnixListener::bind(&address.0)?;
            std::fs::set_permissions(&address.0, PermissionsExt::from_mode(0o600))?;
            Ok(Self(listener))
        }

        pub fn accept(&mut self) -> io::Result<UnixStream> {
            let stream = self.0.accept()?.0;
            stream.set_read_timeout(Some(ANSWER))?;
            Ok(stream)
        }
    }

    pub fn connect(address: &Address) -> io::Result<UnixStream> {
        UnixStream::connect(&address.0)
    }

    pub fn finish(_: &mut UnixStream) {}

    pub fn to_bytes(path: &Path) -> Vec<u8> {
        path.as_os_str().as_bytes().to_vec()
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<PathBuf> {
        Some(OsStr::from_bytes(bytes).into())
    }

    pub fn is_device(path: &Path) -> bool {
        path.starts_with("/dev")
    }
}

#[cfg(windows)]
mod transport {
    use super::*;
    use std::ffi::OsString;
    use std::fs::File;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::path::{Component, Prefix};
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::{
        ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GetLastError, HANDLE, HLOCAL, INVALID_HANDLE_VALUE,
        LocalFree,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{
        GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
        TokenUser,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION,
    };
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeServerProcessId, PIPE_READMODE_BYTE,
        PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

    /// How long another request may take the pipe.
    const BUSY: Duration = Duration::from_secs(3);
    /// For one direction. It only has to make sense, as Windows adds more when needed.
    const BUFFER: u32 = 4096;

    /// The name of the pipe, and the user who may open it.
    #[derive(Clone)]
    pub struct Address {
        name: String,
        user: String,
    }

    impl Address {
        /// None when the folder does not exist, so that nobody can have it open.
        pub fn of(library: &Path) -> Option<Self> {
            let folder = library.canonicalize().ok()?;
            // SAFETY: this handle always exists and is not to be closed.
            let user = user_of(unsafe { GetCurrentProcess() }).ok()?;
            let hash = hash(folder.as_os_str().as_encoded_bytes());
            Some(Self {
                name: format!(r"\\.\pipe\viewer-{user}-{hash:016x}"),
                user,
            })
        }
    }

    /// The security identifier, `S-1-5-21-...`.
    fn user_of(process: HANDLE) -> io::Result<String> {
        let mut token: HANDLE = null_mut();
        // SAFETY: `token` is written to and then belongs to nobody else.
        let token = unsafe {
            if OpenProcessToken(process, TOKEN_QUERY, &raw mut token) == 0 {
                return Err(io::Error::last_os_error());
            }
            OwnedHandle::from_raw_handle(token)
        };
        // With room for the longest identifier, 68 bytes, and aligned for the pointer in it.
        let mut user = [0_u64; 16];
        let mut length = 0;
        // SAFETY: the pointer and the size are those of `user`, which then holds a TOKEN_USER
        // whose identifier lies behind it in the same array. The text is given back.
        unsafe {
            let got = GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                user.as_mut_ptr().cast(),
                size_of_val(&user) as u32,
                &raw mut length,
            );
            if got == 0 {
                return Err(io::Error::last_os_error());
            }
            let sid = (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid;
            let mut text: *mut u16 = null_mut();
            if ConvertSidToStringSidW(sid, &raw mut text) == 0 {
                return Err(io::Error::last_os_error());
            }
            let length = (0..).take_while(|i| *text.add(*i) != 0).count();
            let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
            LocalFree(text as HLOCAL);
            Ok(sid)
        }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    pub struct Listener {
        address: Address,
        /// The one that the next guest gets.
        waiting: File,
    }

    impl Listener {
        /// Fails when another program has this name already, whoever that is.
        pub fn open(address: &Address) -> io::Result<Self> {
            Ok(Self {
                waiting: instance(address, FILE_FLAG_FIRST_PIPE_INSTANCE)?,
                address: address.clone(),
            })
        }

        pub fn accept(&mut self) -> io::Result<File> {
            // SAFETY: the handle is open, and nothing overlaps.
            let connected = unsafe { ConnectNamedPipe(self.waiting.as_raw_handle(), null_mut()) };
            // SAFETY: a plain system call, right after the one that it is about.
            if connected == 0 && unsafe { GetLastError() } != ERROR_PIPE_CONNECTED {
                let error = io::Error::last_os_error();
                self.waiting = instance(&self.address, 0)?;
                return Err(error);
            }
            // Before the guest is served, so that there is a pipe with this name all the time.
            let next = instance(&self.address, 0)?;
            Ok(std::mem::replace(&mut self.waiting, next))
        }
    }

    /// One end of the pipe. Only this user has any rights, and nobody from another computer.
    fn instance(address: &Address, first: u32) -> io::Result<File> {
        let rights = wide(&format!("D:P(A;;GA;;;{})", address.user));
        let name = wide(&address.name);
        let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
        // SAFETY: both texts end with 0. The descriptor is given back after its last use, and
        // the handle belongs to the file only.
        unsafe {
            let made = ConvertStringSecurityDescriptorToSecurityDescriptorW(
                rights.as_ptr(),
                SDDL_REVISION_1,
                &raw mut descriptor,
                null_mut(),
            );
            if made == 0 {
                return Err(io::Error::last_os_error());
            }
            let security = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor,
                bInheritHandle: 0,
            };
            let pipe = CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX | first,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                BUFFER,
                BUFFER,
                0,
                &raw const security,
            );
            let error = io::Error::last_os_error();
            LocalFree(descriptor as HLOCAL);
            if pipe == INVALID_HANDLE_VALUE {
                return Err(error);
            }
            Ok(File::from_raw_handle(pipe))
        }
    }

    pub fn connect(address: &Address) -> io::Result<File> {
        let began = Instant::now();
        let pipe = loop {
            let mut options = File::options();
            // The other side may learn who this is, but not act for this user.
            let options = options
                .read(true)
                .write(true)
                .security_qos_flags(SECURITY_IDENTIFICATION);
            match options.open(&address.name) {
                Err(e)
                    if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32)
                        && began.elapsed() < BUSY =>
                {
                    std::thread::sleep(Duration::from_millis(20));
                }
                result => break result?,
            }
        };
        let mut server = 0;
        // SAFETY: the handle is open, and `server` is written to. The handle of the process
        // belongs to nobody else.
        unsafe {
            if GetNamedPipeServerProcessId(pipe.as_raw_handle(), &raw mut server) == 0 {
                return Err(io::Error::last_os_error());
            }
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, server);
            if process.is_null() {
                return Err(io::Error::last_os_error());
            }
            let process = OwnedHandle::from_raw_handle(process);
            // Somebody else could have taken the name, to learn what is opened here.
            if user_of(process.as_raw_handle())? != address.user {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            // Windows lets a program to the front only when the one in front agrees.
            AllowSetForegroundWindow(server);
        }
        Ok(pipe)
    }

    /// Waits until the answer was read. The pipe forgets it otherwise.
    pub fn finish(pipe: &mut File) {
        let _ = pipe.sync_all();
    }

    pub fn to_bytes(path: &Path) -> Vec<u8> {
        let units = path.as_os_str().encode_wide();
        units.flat_map(u16::to_le_bytes).collect()
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<PathBuf> {
        let (units, rest) = bytes.as_chunks::<2>();
        let units: Vec<u16> = units.iter().map(|u| u16::from_le_bytes(*u)).collect();
        rest.is_empty().then(|| OsString::from_wide(&units).into())
    }

    /// `\\.\PhysicalDrive0`, pipes, and `\\?\` with something else than a drive or share.
    pub fn is_device(path: &Path) -> bool {
        let prefix = path.components().next();
        !matches!(prefix, Some(Component::Prefix(p)) if matches!(
            p.kind(),
            Prefix::Disk(_) | Prefix::VerbatimDisk(_) | Prefix::UNC(..) | Prefix::VerbatimUNC(..)
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(open: &[&Path], import: &[&Path]) -> Paths {
        let list = |p: &[&Path]| p.iter().map(|p| p.to_path_buf()).collect();
        Paths {
            open: list(open),
            import: list(import),
            link: None,
        }
    }

    #[test]
    fn paths_arrive_as_they_were() {
        let root = std::env::temp_dir();
        let (a, b) = (root.join("a file.dcm"), root.join("Bilder \u{fc}\u{4e00}"));
        let sent = paths(&[&a, &b], &[&root]);
        let bytes = sent.to_bytes().unwrap();
        assert_eq!(Paths::read(&bytes[..]), Some(sent));
        assert_eq!(
            Paths::read(&Paths::default().to_bytes().unwrap()[..]),
            Some(Paths::default())
        );
        // Every cut is noticed.
        for length in 0..bytes.len() {
            assert_eq!(Paths::read(&bytes[..length]), None, "{length}");
        }
    }

    #[test]
    fn requests_that_are_wrong_are_refused_as_a_whole() {
        let root = std::env::temp_dir();
        let good = paths(&[&root.join("a")], &[]).to_bytes().unwrap();
        let changed = |at: usize, to: &[u8]| {
            let mut bytes = good.clone();
            bytes[at..at + to.len()].copy_from_slice(to);
            Paths::read(&bytes[..])
        };
        assert!(changed(0, b"V").is_some());
        assert!(changed(0, b"X").is_none());
        let most = u32::MAX.to_le_bytes();
        for (at, wrong) in [(8, &most[..]), (12, &[3]), (13, &most[..])] {
            assert!(changed(at, wrong).is_none(), "{at}");
        }
        let device = if cfg!(windows) {
            r"\\.\PhysicalDrive0"
        } else {
            "/dev/disk0"
        };
        let nul = root.join("a\0b");
        for bad in [Path::new("a.dcm"), Path::new(""), Path::new(device), &nul] {
            let bytes = paths(&[bad], &[]).to_bytes().unwrap();
            assert_eq!(Paths::read(&bytes[..]), None, "{}", bad.display());
        }
        // Too many, too long, and too much.
        let many = vec![root.clone(); MOST_PATHS + 1];
        let long = root.join("x".repeat(LONGEST + 1));
        let much = vec![root.join("x".repeat(3000)); 100];
        for open in [many, vec![long], much] {
            let paths = Paths {
                open,
                ..Paths::default()
            };
            assert_eq!(paths.to_bytes(), None);
        }
    }

    #[test]
    fn a_link_arrives_as_it_was() {
        let link = |text: &str| Paths {
            link: Some(text.into()),
            ..Paths::default()
        };
        let sent = link("horos://?methodName=DisplayStudy&PatientID=M%C3%BC \u{fc}");
        let mut bytes = sent.to_bytes().unwrap();
        assert_eq!(Paths::read(&bytes[..]), Some(sent));
        assert_eq!(link(&"x".repeat(LONGEST_LINK + 1)).to_bytes(), None);
        // Two of them, or something that is no text.
        let one = bytes.split_off(12);
        let two = [&bytes[..8], &[2, 0, 0, 0], &one, &one].concat();
        assert_eq!(Paths::read(&two[..]), None);
        let wrong = [&bytes[..], &[2, 1, 0, 0, 0, 0xff]].concat();
        assert_eq!(Paths::read(&wrong[..]), None);
    }

    fn alone(library: &Path, paths: &Paths) -> Desk {
        match begin(library, paths).unwrap() {
            Start::Alone(desk) => desk.expect("the folder is there"),
            Start::HandedOver => panic!("somebody is there"),
        }
    }

    fn hands_over(library: &Path, paths: &Paths) -> bool {
        matches!(begin(library, paths), Ok(Start::HandedOver))
    }

    #[test]
    fn a_second_start_reaches_the_first_one() {
        let folder = tempfile::tempdir().unwrap();
        let library = folder.path().join("library");
        let sent = paths(&[&folder.path().join("a.dcm")], &[]);
        assert!(matches!(begin(&library, &sent), Ok(Start::Alone(None))));
        std::fs::create_dir(&library).unwrap();
        let desk = alone(&library, &sent);
        assert!(hands_over(&library, &sent));
        assert_eq!(desk.inbox.try_iter().next(), Some(sent.clone()));

        // Many at once, while nobody takes them out.
        std::thread::scope(|s| {
            for _ in 0..30 {
                s.spawn(|| assert!(hands_over(&library, &sent)));
            }
        });
        assert_eq!(desk.inbox.try_iter().count(), 30);

        // Garbage gets an answer and does no harm.
        let address = Address::of(&library).unwrap();
        let mut stream = connect(&address).unwrap();
        let _ = stream.write_all(&[7; 64]);
        let mut answer = [0];
        assert!(stream.read_exact(&mut answer).is_err() || answer == [NOT_NOW]);
        drop(stream);
        // Without paths it only comes to the front.
        assert!(hands_over(&library, &Paths::default()));
        let arrived: Vec<_> = desk.inbox.try_iter().collect();
        assert_eq!(arrived, [Paths::default()]);
        let many = Paths {
            open: vec![folder.path().into(); MOST_PATHS + 1],
            ..Paths::default()
        };
        assert!(begin(&library, &many).is_err());

        // The program ends. The next one goes on alone and takes its place.
        desk.close();
        let next = alone(&library, &sent);
        assert_eq!(desk.inbox.try_iter().count(), 0);
        let began = Instant::now();
        while send(&address, &sent) != Ok(Reply::Taken) {
            assert!(began.elapsed() < Duration::from_secs(60));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(next.inbox.try_iter().count(), 1);
    }

    #[test]
    #[cfg(windows)]
    fn of_many_that_start_at_once_one_stays() {
        let folder = tempfile::tempdir().unwrap();
        let sent = paths(&[&folder.path().join("a.dcm")], &[]);
        let start = || begin(folder.path(), &sent).unwrap();
        let all: Vec<_> = std::thread::scope(|s| {
            let all: Vec<_> = (0..12).map(|_| s.spawn(start)).collect();
            all.into_iter().map(|t| t.join().unwrap()).collect()
        });
        let stays = all.iter().filter_map(|s| match s {
            Start::Alone(desk) => desk.as_ref(),
            Start::HandedOver => None,
        });
        let stays: Vec<_> = stays.collect();
        assert_eq!(stays.len(), 1);
        assert_eq!(stays[0].inbox.try_iter().count(), 11);
    }
}
