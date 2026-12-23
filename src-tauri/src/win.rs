use crate::project::{self, Launch};
use serde::Serialize;
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, BufRead, BufReader, Read, Write},
    mem::{size_of, zeroed},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    thread,
    time::{Duration, Instant},
};
use url::Url;
use windows_sys::Win32::{
    Foundation::{
        SetHandleInformation, ERROR_INSUFFICIENT_BUFFER, HANDLE, HANDLE_FLAG_INHERIT,
        WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID,
        TCP_TABLE_OWNER_PID_LISTENER,
    },
    Networking::WinSock::{AF_INET, AF_INET6},
    Security::SECURITY_ATTRIBUTES,
    System::{JobObjects::*, Pipes::CreatePipe, Threading::*},
    UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
};

fn last_error() -> io::Error {
    io::Error::last_os_error()
}

fn checked(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(last_error())
    } else {
        Ok(())
    }
}

fn wide(value: &OsStr) -> io::Result<Vec<u16>> {
    let mut units: Vec<_> = value.encode_wide().collect();
    if units.contains(&0) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Embedded NUL."));
    }
    units.push(0);
    Ok(units)
}

fn quote(value: &OsStr) -> OsString {
    let mut output = vec![b'"' as u16];
    let mut slashes = 0;
    for unit in value.encode_wide() {
        match unit {
            92 => slashes += 1,
            34 => {
                output.extend(std::iter::repeat_n(92, slashes * 2 + 1));
                output.push(unit);
                slashes = 0;
            }
            _ => {
                output.extend(std::iter::repeat_n(92, slashes));
                output.push(unit);
                slashes = 0;
            }
        }
    }
    output.extend(std::iter::repeat_n(92, slashes * 2));
    output.push(34);
    OsString::from_wide(&output)
}

fn handle(value: HANDLE) -> io::Result<OwnedHandle> {
    if value.is_null() {
        Err(last_error())
    } else {
        Ok(unsafe { OwnedHandle::from_raw_handle(value) })
    }
}

fn pipe(inherit_reader: bool) -> io::Result<(OwnedHandle, OwnedHandle)> {
    let security = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: 1,
    };
    let (mut reader, mut writer) = (null_mut(), null_mut());
    unsafe {
        checked(CreatePipe(&mut reader, &mut writer, &security, 0))?;
    }
    let reader = handle(reader)?;
    let writer = handle(writer)?;
    let private = if inherit_reader { &writer } else { &reader };
    unsafe {
        checked(SetHandleInformation(
            private.as_raw_handle(),
            HANDLE_FLAG_INHERIT,
            0,
        ))?;
    }
    Ok((reader, writer))
}

struct Attributes {
    _buffer: Vec<usize>,
    ptr: LPPROC_THREAD_ATTRIBUTE_LIST,
}

impl Attributes {
    fn new() -> io::Result<Self> {
        let mut bytes = 0;
        unsafe {
            InitializeProcThreadAttributeList(null_mut(), 2, 0, &mut bytes);
        }
        if bytes == 0 {
            return Err(last_error());
        }
        let mut buffer = vec![0usize; bytes.div_ceil(size_of::<usize>())];
        let ptr = buffer.as_mut_ptr().cast();
        unsafe {
            checked(InitializeProcThreadAttributeList(ptr, 2, 0, &mut bytes))?;
        }
        Ok(Self {
            _buffer: buffer,
            ptr,
        })
    }

    fn set(&self, kind: u32, handles: &[HANDLE]) -> io::Result<()> {
        unsafe {
            checked(UpdateProcThreadAttribute(
                self.ptr,
                0,
                kind as usize,
                handles.as_ptr().cast(),
                std::mem::size_of_val(handles),
                null_mut(),
                null_mut(),
            ))
        }
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        unsafe {
            DeleteProcThreadAttributeList(self.ptr);
        }
    }
}

pub struct ChildJob {
    job: OwnedHandle,
    root: OwnedHandle,
    pub pid: u32,
}

impl ChildJob {
    pub fn spawn(launch: &Launch, folder: &Path) -> io::Result<(Self, File, File)> {
        let job = handle(unsafe { CreateJobObjectW(null(), null()) })?;
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        unsafe {
            checked(SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ))?;
        }

        let (stdin, writer) = pipe(true)?;
        drop(writer);
        let (stdout, stdout_child) = pipe(false)?;
        let (stderr, stderr_child) = pipe(false)?;
        let inherited = [
            stdin.as_raw_handle(),
            stdout_child.as_raw_handle(),
            stderr_child.as_raw_handle(),
        ];
        let jobs = [job.as_raw_handle()];
        let attributes = Attributes::new()?;
        attributes.set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &inherited)?;
        attributes.set(PROC_THREAD_ATTRIBUTE_JOB_LIST, &jobs)?;

        let mut startup: STARTUPINFOEXW = unsafe { zeroed() };
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        (
            startup.StartupInfo.hStdInput,
            startup.StartupInfo.hStdOutput,
            startup.StartupInfo.hStdError,
        ) = (inherited[0], inherited[1], inherited[2]);
        startup.lpAttributeList = attributes.ptr;
        let mut process_info: PROCESS_INFORMATION = unsafe { zeroed() };
        let program = wide(launch.program.as_os_str())?;
        let mut command = quote(launch.program.as_os_str());
        for argument in &launch.args {
            command.push(" ");
            command.push(quote(OsStr::new(argument)));
        }
        let mut command = wide(&command)?;
        let cwd = wide(project::display_path(folder).as_os_str())?;
        // Pass only the three child stdio handles. The job handle stays in Steve.
        unsafe {
            checked(CreateProcessW(
                program.as_ptr(),
                command.as_mut_ptr(),
                null(),
                null(),
                1,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW,
                null(),
                cwd.as_ptr(),
                &startup.StartupInfo,
                &mut process_info,
            ))?;
        }
        let root = handle(process_info.hProcess)?;
        drop(handle(process_info.hThread)?);
        Ok((
            Self {
                job,
                root,
                pid: process_info.dwProcessId,
            },
            File::from(stdout),
            File::from(stderr),
        ))
    }

    pub fn root_exit(&self) -> io::Result<Option<u32>> {
        match unsafe { WaitForSingleObject(self.root.as_raw_handle(), 0) } {
            WAIT_TIMEOUT => Ok(None),
            WAIT_OBJECT_0 => {
                let mut code = 0;
                unsafe {
                    checked(GetExitCodeProcess(self.root.as_raw_handle(), &mut code))?;
                }
                Ok(Some(code))
            }
            _ => Err(last_error()),
        }
    }

    pub fn contains(&self, pid: u32) -> bool {
        let Ok(process) = handle(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) })
        else {
            return false;
        };
        let mut member = 0;
        unsafe {
            IsProcessInJob(
                process.as_raw_handle(),
                self.job.as_raw_handle(),
                &mut member,
            ) != 0
                && member != 0
        }
    }

    pub fn active(&self) -> io::Result<u32> {
        let mut accounting: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { zeroed() };
        unsafe {
            checked(QueryInformationJobObject(
                self.job.as_raw_handle(),
                JobObjectBasicAccountingInformation,
                (&mut accounting as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                null_mut(),
            ))?;
        }
        Ok(accounting.ActiveProcesses)
    }

    fn process_ids(&self) -> io::Result<Vec<u32>> {
        let mut capacity = (self.active()? as usize).max(16);
        for _ in 0..5 {
            // Two DWORD counts, followed by a pointer-sized array.
            let header = 2 * size_of::<u32>();
            let bytes = header + capacity * size_of::<usize>();
            let mut buffer = vec![0usize; bytes.div_ceil(size_of::<usize>())];
            let ok = unsafe {
                QueryInformationJobObject(
                    self.job.as_raw_handle(),
                    JobObjectBasicProcessIdList,
                    buffer.as_mut_ptr().cast(),
                    bytes as u32,
                    null_mut(),
                )
            };
            if ok != 0 {
                let base = buffer.as_ptr().cast::<u8>();
                let count =
                    unsafe { base.add(size_of::<u32>()).cast::<u32>().read_unaligned() } as usize;
                let first = unsafe { base.add(header).cast::<usize>() };
                return Ok((0..count.min(capacity))
                    .map(|i| unsafe { first.add(i).read_unaligned() as u32 })
                    .collect());
            }
            let error = last_error();
            if !matches!(error.raw_os_error(), Some(234 | 122)) {
                return Err(error);
            }
            capacity *= 2;
        }
        Err(io::Error::other("Unable to enumerate managed processes."))
    }

    pub fn stop(&self) -> io::Result<()> {
        let ids = self.process_ids()?;
        let mut processes = Vec::with_capacity(ids.len());
        for pid in ids {
            // Holding this handle prevents PID reuse while shutdown is checked.
            if let Ok(process) = handle(unsafe {
                OpenProcess(
                    PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                    0,
                    pid,
                )
            }) {
                let mut member = 0;
                let associated = unsafe {
                    IsProcessInJob(
                        process.as_raw_handle(),
                        self.job.as_raw_handle(),
                        &mut member,
                    )
                };
                if associated != 0 && member != 0 {
                    processes.push((pid, process));
                }
            }
        }
        if self.active()? != 0 {
            unsafe {
                checked(TerminateJobObject(self.job.as_raw_handle(), 1))?;
            }
        }
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            let processes_exited = processes.iter().all(|(_, process)| unsafe {
                WaitForSingleObject(process.as_raw_handle(), 0) == WAIT_OBJECT_0
            });
            let root_exited = self.root_exit()?.is_some();
            if root_exited
                && processes_exited
                && self.active()? == 0
                && !listeners()?.iter().any(|listener| {
                    listener.pid == self.pid
                        || processes.iter().any(|(pid, _)| *pid == listener.pid)
                })
            {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Could not confirm managed process exit and TCP listener release.",
                ));
            }
            thread::sleep(Duration::from_millis(25));
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Listener {
    pub address: SocketAddr,
    pub pid: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PortState {
    Unknown,
    Free,
    InUse,
    Managed,
}

fn table<T: Copy>(family: u16) -> io::Result<Vec<T>> {
    let mut bytes = 0;
    let code = unsafe {
        GetExtendedTcpTable(
            null_mut(),
            &mut bytes,
            0,
            family.into(),
            TCP_TABLE_OWNER_PID_LISTENER,
            0,
        )
    };
    if code != ERROR_INSUFFICIENT_BUFFER {
        return Err(io::Error::from_raw_os_error(code as i32));
    }
    for _ in 0..4 {
        let mut buffer = vec![0u32; (bytes as usize).div_ceil(size_of::<u32>())];
        let status = unsafe {
            GetExtendedTcpTable(
                buffer.as_mut_ptr().cast(),
                &mut bytes,
                0,
                family.into(),
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            )
        };
        if status == ERROR_INSUFFICIENT_BUFFER {
            continue;
        }
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        let max_rows = (bytes as usize).saturating_sub(size_of::<u32>()) / size_of::<T>();
        let count = (buffer[0] as usize).min(max_rows);
        let first = unsafe { buffer.as_ptr().add(1).cast::<T>() };
        return Ok((0..count)
            .map(|index| unsafe { first.add(index).read_unaligned() })
            .collect());
    }
    Err(io::Error::other(
        "The Windows TCP table changed during inspection.",
    ))
}

pub fn listeners() -> io::Result<Vec<Listener>> {
    let v4 = table::<MIB_TCPROW_OWNER_PID>(AF_INET)?
        .into_iter()
        .map(|row| Listener {
            address: SocketAddr::new(
                Ipv4Addr::from(row.dwLocalAddr.to_ne_bytes()).into(),
                u16::from_be(row.dwLocalPort as u16),
            ),
            pid: row.dwOwningPid,
        });
    let v6 = table::<MIB_TCP6ROW_OWNER_PID>(AF_INET6)?
        .into_iter()
        .map(|row| Listener {
            address: SocketAddr::new(
                Ipv6Addr::from(row.ucLocalAddr).into(),
                u16::from_be(row.dwLocalPort as u16),
            ),
            pid: row.dwOwningPid,
        });
    Ok(v4.chain(v6).collect())
}

fn addresses(url: &Url) -> Vec<SocketAddr> {
    let port = url.port_or_known_default().unwrap_or(80);
    let ipv4 = SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port);
    let ipv6 = SocketAddr::new(Ipv6Addr::LOCALHOST.into(), port);
    match url.host_str() {
        Some("127.0.0.1") => vec![ipv4],
        Some("[::1]") => vec![ipv6],
        _ => vec![ipv4, ipv6],
    }
}

fn covers(row: SocketAddr, target: SocketAddr) -> bool {
    row.port() == target.port()
        && (row.ip() == target.ip()
            || match (row.ip(), target.ip()) {
                (IpAddr::V4(ip), IpAddr::V4(_)) => ip.is_unspecified(),
                (IpAddr::V6(ip), IpAddr::V6(_)) => ip.is_unspecified(),
                // IPv6 wildcard listeners may also receive IPv4. Refuse ambiguous ownership.
                (IpAddr::V6(ip), IpAddr::V4(target)) => {
                    ip.is_unspecified() || ip.to_ipv4_mapped() == Some(target)
                }
                _ => false,
            })
}

pub fn port_state(url: &Url, rows: Option<&[Listener]>, job: Option<&ChildJob>) -> PortState {
    let Some(rows) = rows else {
        return PortState::Unknown;
    };
    let targets = addresses(url);
    let mut matching = rows
        .iter()
        .filter(|row| targets.iter().any(|target| covers(row.address, *target)))
        .peekable();
    if matching.peek().is_none() {
        return PortState::Free;
    }
    // A listener with an inaccessible or unavailable PID still occupies the endpoint.
    if job.is_some_and(|job| matching.all(|row| job.contains(row.pid))) {
        PortState::Managed
    } else {
        PortState::InUse
    }
}

#[cfg(test)]
pub fn occupied(url: &Url, rows: &[Listener]) -> bool {
    port_state(url, Some(rows), None) == PortState::InUse
}

fn exclusively_owned(job: &ChildJob, target: SocketAddr, rows: &[Listener]) -> bool {
    let mut matching = rows
        .iter()
        .filter(|row| covers(row.address, target))
        .peekable();
    matching.peek().is_some() && matching.all(|row| job.contains(row.pid))
}

pub fn has_owned_listener(job: &ChildJob, url: &Url, rows: &[Listener]) -> bool {
    addresses(url)
        .iter()
        .any(|address| exclusively_owned(job, *address, rows))
}

fn probe(url: &Url, target: SocketAddr) -> io::Result<bool> {
    let wait = Duration::from_millis(200);
    let mut socket = TcpStream::connect_timeout(&target, wait)?;
    socket.set_read_timeout(Some(wait))?;
    socket.set_write_timeout(Some(wait))?;
    let authority = &url[url::Position::BeforeHost..url::Position::AfterPort];
    let path = &url[url::Position::BeforePath..url::Position::AfterQuery];
    write!(
        socket,
        "GET {path} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n"
    )?;
    let mut first_line = Vec::new();
    {
        let mut stream = BufReader::new(&mut socket).take(1024);
        stream.read_until(b'\n', &mut first_line)?;
    }
    let status = String::from_utf8_lossy(&first_line);
    let mut parts = status.split_whitespace();
    Ok(parts
        .next()
        .is_some_and(|protocol| protocol.starts_with("HTTP/1."))
        && parts
            .next()
            .and_then(|code| code.parse::<u16>().ok())
            .is_some_and(|code| (200..400).contains(&code)))
}

fn owns_all_matching_listeners(job: &ChildJob, url: &Url, rows: &[Listener]) -> bool {
    let targets = addresses(url);
    rows.iter()
        .filter(|row| targets.iter().any(|target| covers(row.address, *target)))
        .all(|row| job.contains(row.pid))
}

pub fn ready(job: &ChildJob, url: &Url, rows: &[Listener]) -> bool {
    // A localhost navigation may use either address family. Check for a competing owner on both.
    if !owns_all_matching_listeners(job, url, rows) {
        return false;
    }
    addresses(url).into_iter().any(|target| {
        exclusively_owned(job, target, rows)
            && probe(url, target).unwrap_or(false)
            && listeners().is_ok_and(|current| {
                exclusively_owned(job, target, &current)
                    && owns_all_matching_listeners(job, url, &current)
            })
    })
}

pub fn open_browser(url: &Url) -> Result<(), String> {
    let target = wide(OsStr::new(url.as_str())).map_err(|error| error.to_string())?;
    let verb = wide(OsStr::new("open")).map_err(|error| error.to_string())?;
    let result = unsafe {
        ShellExecuteW(
            null_mut(),
            verb.as_ptr(),
            target.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    if result <= 32 {
        Err(format!(
            "Windows could not dispatch the browser request (ShellExecute code {result})."
        ))
    } else {
        Ok(())
    }
}

pub fn open_terminal(folder: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let folder = project::canonical_folder(folder)?;
    let system = std::env::var_os("SystemRoot").ok_or("SystemRoot is unavailable.")?;
    let executable = Path::new(&system).join("System32/WindowsPowerShell/v1.0/powershell.exe");
    std::process::Command::new(executable)
        .arg("-NoLogo")
        .arg("-NoProfile")
        .current_dir(project::display_path(&folder))
        .creation_flags(CREATE_NEW_CONSOLE)
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[derive(Clone, Copy)]
pub struct Editor {
    name: &'static str,
    executable: &'static str,
    installation_dir: &'static str,
}

impl Editor {
    pub const VS_CODE: Self = Self {
        name: "VS Code",
        executable: "Code.exe",
        installation_dir: "Microsoft VS Code",
    };

    pub(crate) fn find(
        self,
        installation_roots: impl IntoIterator<Item = PathBuf>,
        search_path: impl IntoIterator<Item = PathBuf>,
    ) -> Result<PathBuf, String> {
        let installed = installation_roots
            .into_iter()
            .map(|root| root.join(self.installation_dir).join(self.executable));
        let on_path = search_path.into_iter().flat_map(|directory| {
            let direct = directory.join(self.executable);
            let relative_to_cli = directory
                .file_name()
                .filter(|name| name.eq_ignore_ascii_case("bin"))
                .and_then(|_| directory.parent())
                .map(|parent| parent.join(self.executable));
            std::iter::once(direct).chain(relative_to_cli)
        });
        installed.chain(on_path)
            .find(|path| path.is_absolute() && path.is_file())
            .ok_or_else(|| format!("{} was not found. Install it or add its executable directory to PATH, then restart Steve.", self.name))
    }
}

pub fn open_editor(editor: Editor, folder: &Path) -> Result<(), String> {
    let installation_roots = std::env::var_os("LOCALAPPDATA")
        .map(|path| PathBuf::from(path).join("Programs"))
        .into_iter()
        .chain(
            ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"]
                .into_iter()
                .filter_map(|name| std::env::var_os(name).map(PathBuf::from)),
        );
    let search_path = std::env::var_os("PATH").unwrap_or_default();
    let executable = editor.find(installation_roots, std::env::split_paths(&search_path))?;
    let folder = project::display_path(folder);
    std::process::Command::new(executable)
        .arg(&folder)
        .current_dir(&folder)
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("Could not start {}: {error}", editor.name))
}

#[cfg(test)]
pub fn process_alive(pid: u32) -> bool {
    use windows_sys::Win32::System::Threading::PROCESS_SYNCHRONIZE;
    let Ok(process) = handle(unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) }) else {
        return false;
    };
    unsafe { WaitForSingleObject(process.as_raw_handle(), 0) == WAIT_TIMEOUT }
}
