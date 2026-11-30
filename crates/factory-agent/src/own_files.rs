//! Files Claktory itself opens in a folder agents' commands write too (an
//! agent's own folder, a chat's): never through a link left there. A
//! contained command can't reach the person's files, but it can leave a
//! symbolic link, or another name of one of their files (a hard link), in
//! its own folder for Claktory, which isn't contained, to read or write
//! through.
//!
//! Every path is opened one folder at a time from the folder's root (held
//! open, its own name never a link), each folder without following a link,
//! and the file itself without following one; a file Claktory reads or
//! writes in place must be a regular file with no other name. A file
//! replaced whole is written afresh beside it and renamed over it, which
//! replaces a link there rather than writing through it.

use std::fs::File;
use std::io;
use std::path::{Component, Path, PathBuf};

/// How a file is opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    Read,
    /// Read and written in place.
    ReadWrite,
    /// Read and written in place; made, empty, when it isn't there.
    ReadWriteOrCreate,
    /// Written at its end; it must be there already.
    Append,
    /// Written at its end; made, empty, when it isn't there.
    AppendOrCreate,
    /// Made afresh, written at its end; refused when anything has its name.
    CreateNew,
}

/// A folder agents' commands write in, whose files Claktory opens with
/// these rules. Its root is trusted as far as its own name: only Claktory
/// makes it, in a folder no agent writes.
#[derive(Clone, Debug)]
pub struct OwnFolder {
    root: PathBuf,
}

impl OwnFolder {
    pub fn new(root: impl Into<PathBuf>) -> OwnFolder {
        OwnFolder { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `path`, inside the folder, opened `how`.
    pub fn open(&self, path: &Path, how: How) -> io::Result<File> {
        imp::open(self, path, how, None)
    }

    /// `path` made afresh, `mode` given to it as it's made.
    pub fn create_new(&self, path: &Path, mode: u32) -> io::Result<File> {
        imp::open(self, path, How::CreateNew, Some(mode))
    }

    /// Reads `path` whole.
    pub fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        use std::io::Read;
        let mut bytes = Vec::new();
        self.open(path, How::Read)?.read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    pub fn read_to_string(&self, path: &Path) -> io::Result<String> {
        String::from_utf8(self.read(path)?).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    /// Makes `path` and the folders on the way to it, none through a link.
    pub fn create_dir_all(&self, path: &Path) -> io::Result<()> {
        imp::create_dir_all(self, path)
    }

    /// Writes `path` whole or not at all: into a new file beside it, then
    /// renamed over it, given `mode` (else as a new file is) on the open
    /// file. The folders on the way are made.
    pub fn replace(&self, path: &Path, bytes: &[u8], mode: Option<u32>) -> io::Result<()> {
        use std::io::Write;
        self.replace_with(path, mode, |file| file.write_all(bytes))
    }

    /// `replace`, with what `write` puts in the new file.
    pub fn replace_with(&self, path: &Path, mode: Option<u32>, write: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
        imp::replace_with(self, path, mode, write)
    }

    /// Moves `from`, a file in a folder of Claktory's own that no agent
    /// writes, to `to` inside this folder; whatever is at `to`, a link too,
    /// is replaced, never written through. Fails across disks, as a rename
    /// does.
    pub fn move_in(&self, from: &Path, to: &Path) -> io::Result<()> {
        imp::move_in(self, from, to)
    }

    /// Moves `from`, inside this folder, to `to` in a folder of Claktory's
    /// own that no agent writes. Fails across disks, as a rename does.
    pub fn move_out(&self, from: &Path, to: &Path) -> io::Result<()> {
        imp::move_out(self, from, to)
    }

    /// Renames `from` to `to`, both inside the folder: whatever is at `to`,
    /// a link too, is replaced, never written through.
    pub fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        imp::rename(self, from, to)
    }

    /// Removes the file (or link) `path`, never one a link on the way
    /// leads to.
    pub fn remove_file(&self, path: &Path) -> io::Result<()> {
        imp::remove_file(self, path)
    }

    /// Removes the folder `path` and all in it: first moved, without
    /// following a link on the way, to a new name directly in the root,
    /// then removed from there, where no link stands between.
    pub fn remove_dir_all(&self, path: &Path) -> io::Result<()> {
        let aside = self.root.join(format!(".removing-{:016x}", rand::random::<u64>()));
        imp::rename(self, path, &aside)?;
        std::fs::remove_dir_all(&aside)
    }

    /// Gives the file `from` a second name `to`, both inside the folder,
    /// never linking what a link at `from` leads to.
    pub fn hard_link(&self, from: &Path, to: &Path) -> io::Result<()> {
        imp::hard_link(self, from, to)
    }

    /// A socket listening at `path`: bound at a fresh name, checked to be
    /// in the folder held open, then renamed over whatever an agent's
    /// command left at `path`. With the device and inode it has there.
    #[cfg(unix)]
    pub fn bind(&self, path: &Path) -> io::Result<(std::os::unix::net::UnixListener, (u64, u64))> {
        imp::bind(self, path)
    }

    /// `path`'s parts below the root, each a plain name.
    fn parts<'a>(&self, path: &'a Path) -> io::Result<Vec<&'a std::ffi::OsStr>> {
        let outside = || io::Error::new(io::ErrorKind::InvalidInput, format!("{} isn't in {}", path.display(), self.root.display()));
        let rest = path.strip_prefix(&self.root).map_err(|_| outside())?;
        rest.components().map(|part| if let Component::Normal(part) = part { Ok(part) } else { Err(outside()) }).collect()
    }
}

/// The error for a link, or a file with another name, where Claktory
/// opens a file of its own.
fn not_own(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("{} is a link or has another name, which Claktory never opens in an agent's folder", path.display()),
    )
}

#[cfg(unix)]
mod imp {
    use std::ffi::{CString, OsStr};
    use std::fs::File;
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::Path;

    use super::{How, OwnFolder, not_own};

    const FOLDER: libc::c_int = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;

    fn c(name: &OsStr) -> io::Result<CString> {
        CString::new(name.as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
    }

    fn owned(fd: libc::c_int) -> io::Result<OwnedFd> {
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a descriptor the call before just gave us, owned from here.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    /// A link where a folder or a file of its own should be: what opening
    /// it without following answers.
    fn is_link(error: &io::Error) -> bool {
        matches!(error.raw_os_error(), Some(libc::ELOOP) | Some(libc::ENOTDIR) | Some(libc::EMLINK))
    }

    /// The folder holding `path`, held open, and `path`'s last name; the
    /// folders on the way made when `make`.
    fn parent(folder: &OwnFolder, path: &Path, make: bool) -> io::Result<(OwnedFd, CString)> {
        let parts = folder.parts(path)?;
        let Some((last, between)) = parts.split_last() else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{} is the folder itself", path.display())));
        };
        let held = walk(folder, path, between, make)?;
        Ok((held, c(last)?))
    }

    /// The root, then each of `parts` in turn, opened without following a
    /// link; made when missing and `make`.
    fn walk(folder: &OwnFolder, path: &Path, parts: &[&OsStr], make: bool) -> io::Result<OwnedFd> {
        let root = c(folder.root.as_os_str())?;
        // SAFETY: a valid C string.
        let open_root = || owned(unsafe { libc::open(root.as_ptr(), FOLDER) });
        let opened = match open_root() {
            // The root is Claktory's to make, where no agent writes.
            Err(error) if make && error.raw_os_error() == Some(libc::ENOENT) => {
                std::fs::create_dir_all(&folder.root)?;
                open_root()
            }
            other => other,
        };
        let mut held = opened.map_err(|error| if is_link(&error) { not_own(&folder.root) } else { error })?;
        for part in parts {
            let name = c(part)?;
            // SAFETY: a valid C string, relative to a folder we hold open.
            let open = |at: &OwnedFd| owned(unsafe { libc::openat(at.as_raw_fd(), name.as_ptr(), FOLDER) });
            let opened = match open(&held) {
                Err(error) if make && error.raw_os_error() == Some(libc::ENOENT) => {
                    // SAFETY: as above.
                    if unsafe { libc::mkdirat(held.as_raw_fd(), name.as_ptr(), 0o777) } != 0 {
                        let error = io::Error::last_os_error();
                        if error.raw_os_error() != Some(libc::EEXIST) {
                            return Err(error);
                        }
                    }
                    open(&held)
                }
                other => other,
            };
            held = opened.map_err(|error| if is_link(&error) { not_own(path) } else { error })?;
        }
        Ok(held)
    }

    /// A regular file with no other name, or the reason it isn't one.
    fn only_name(file: File, path: &Path) -> io::Result<File> {
        let metadata = file.metadata()?;
        if !metadata.file_type().is_file() || metadata.nlink() != 1 {
            return Err(not_own(path));
        }
        Ok(file)
    }

    pub(super) fn open(folder: &OwnFolder, path: &Path, how: How, mode: Option<u32>) -> io::Result<File> {
        let creates = matches!(how, How::ReadWriteOrCreate | How::AppendOrCreate | How::CreateNew);
        let (held, name) = parent(folder, path, creates)?;
        let access = match how {
            How::Read => libc::O_RDONLY,
            How::ReadWrite => libc::O_RDWR,
            How::ReadWriteOrCreate => libc::O_RDWR | libc::O_CREAT,
            How::Append => libc::O_WRONLY | libc::O_APPEND,
            How::AppendOrCreate => libc::O_WRONLY | libc::O_APPEND | libc::O_CREAT,
            How::CreateNew => libc::O_WRONLY | libc::O_APPEND | libc::O_CREAT | libc::O_EXCL,
        };
        // Never waits on a pipe left at the name: refused below as not a file.
        let flags = access | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
        // SAFETY: a valid C string, relative to a folder we hold open.
        let fd = owned(unsafe { libc::openat(held.as_raw_fd(), name.as_ptr(), flags, mode.unwrap_or(0o666) as libc::c_uint) })
            .map_err(|error| if is_link(&error) { not_own(path) } else { error })?;
        let file = only_name(File::from(fd), path)?;
        // Back to blocking, which a task writing to it expects.
        // SAFETY: a descriptor we own; F_SETFL with plain flags.
        unsafe {
            let flags = libc::fcntl(file.as_raw_fd(), libc::F_GETFL);
            if flags >= 0 {
                libc::fcntl(file.as_raw_fd(), libc::F_SETFL, flags & !libc::O_NONBLOCK);
            }
        }
        Ok(file)
    }

    pub(super) fn create_dir_all(folder: &OwnFolder, path: &Path) -> io::Result<()> {
        let parts = folder.parts(path)?;
        walk(folder, path, &parts, true).map(drop)
    }

    pub(super) fn replace_with(
        folder: &OwnFolder,
        path: &Path,
        mode: Option<u32>,
        write: impl FnOnce(&mut File) -> io::Result<()>,
    ) -> io::Result<()> {
        let (held, name) = parent(folder, path, true)?;
        loop {
            let mut tmp = name.as_bytes().to_vec();
            tmp.extend_from_slice(format!(".{:016x}.tmp", rand::random::<u64>()).as_bytes());
            let tmp = CString::new(tmp).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
            let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
            // SAFETY: a valid C string, relative to a folder we hold open.
            let mut file = match owned(unsafe { libc::openat(held.as_raw_fd(), tmp.as_ptr(), flags, 0o666 as libc::c_uint) }) {
                Ok(fd) => File::from(fd),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            };
            let written = write(&mut file)
                .and_then(|()| mode.map_or(Ok(()), |mode| file.set_permissions(std::fs::Permissions::from_mode(mode))))
                .and_then(|()| {
                    // SAFETY: valid C strings, relative to a folder we hold open.
                    if unsafe { libc::renameat(held.as_raw_fd(), tmp.as_ptr(), held.as_raw_fd(), name.as_ptr()) } != 0 {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(())
                });
            if written.is_err() {
                // SAFETY: as above.
                unsafe { libc::unlinkat(held.as_raw_fd(), tmp.as_ptr(), 0) };
            }
            return written;
        }
    }

    pub(super) fn move_in(folder: &OwnFolder, from: &Path, to: &Path) -> io::Result<()> {
        let (Some(source), Some(from_name)) = (from.parent(), from.file_name()) else {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        };
        let source = std::fs::File::open(source)?;
        let from_name = c(from_name)?;
        let (to_folder, to_name) = parent(folder, to, true)?;
        // SAFETY: valid C strings, relative to folders we hold open.
        if unsafe { libc::renameat(source.as_raw_fd(), from_name.as_ptr(), to_folder.as_raw_fd(), to_name.as_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) fn move_out(folder: &OwnFolder, from: &Path, to: &Path) -> io::Result<()> {
        let (from_folder, from_name) = parent(folder, from, false)?;
        let (Some(target), Some(to_name)) = (to.parent(), to.file_name()) else {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        };
        let target = std::fs::File::open(target)?;
        let to_name = c(to_name)?;
        // SAFETY: valid C strings, relative to folders we hold open.
        if unsafe { libc::renameat(from_folder.as_raw_fd(), from_name.as_ptr(), target.as_raw_fd(), to_name.as_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) fn rename(folder: &OwnFolder, from: &Path, to: &Path) -> io::Result<()> {
        let (from_folder, from_name) = parent(folder, from, false)?;
        let (to_folder, to_name) = parent(folder, to, true)?;
        // SAFETY: valid C strings, relative to folders we hold open.
        if unsafe { libc::renameat(from_folder.as_raw_fd(), from_name.as_ptr(), to_folder.as_raw_fd(), to_name.as_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) fn hard_link(folder: &OwnFolder, from: &Path, to: &Path) -> io::Result<()> {
        let (from_folder, from_name) = parent(folder, from, false)?;
        let (to_folder, to_name) = parent(folder, to, true)?;
        // SAFETY: valid C strings, relative to folders we hold open; flags 0
        // never follows a link at `from`.
        if unsafe { libc::linkat(from_folder.as_raw_fd(), from_name.as_ptr(), to_folder.as_raw_fd(), to_name.as_ptr(), 0) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) fn bind(folder: &OwnFolder, path: &Path) -> io::Result<(std::os::unix::net::UnixListener, (u64, u64))> {
        let (held, name) = parent(folder, path, false)?;
        // Short: a socket's whole path has room for about a hundred bytes.
        let fresh = format!(".{:012x}.sock", rand::random::<u64>() & 0xffff_ffff_ffff);
        let listener = std::os::unix::net::UnixListener::bind(path.with_file_name(&fresh))?;
        let fresh = c(OsStr::new(&fresh))?;
        // SAFETY: an all-zero stat is a valid value to be overwritten.
        let mut made: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: a valid C string, relative to a folder we hold open, and a
        // stat to fill.
        let found = unsafe { libc::fstatat(held.as_raw_fd(), fresh.as_ptr(), &mut made, libc::AT_SYMLINK_NOFOLLOW) } == 0;
        // SAFETY: no arguments.
        let mine = made.st_uid == unsafe { libc::geteuid() };
        if !found || made.st_mode & libc::S_IFMT != libc::S_IFSOCK || !mine {
            // Bound through a folder swapped for a link: not in the one held.
            return Err(not_own(path));
        }
        // SAFETY: valid C strings, relative to a folder we hold open.
        if unsafe { libc::renameat(held.as_raw_fd(), fresh.as_ptr(), held.as_raw_fd(), name.as_ptr()) } != 0 {
            let error = io::Error::last_os_error();
            // SAFETY: as above.
            unsafe { libc::unlinkat(held.as_raw_fd(), fresh.as_ptr(), 0) };
            return Err(error);
        }
        Ok((listener, (made.st_dev as u64, made.st_ino as u64)))
    }

    pub(super) fn remove_file(folder: &OwnFolder, path: &Path) -> io::Result<()> {
        let (held, name) = parent(folder, path, false)?;
        // SAFETY: a valid C string, relative to a folder we hold open.
        if unsafe { libc::unlinkat(held.as_raw_fd(), name.as_ptr(), 0) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

/// On Windows, each folder on the way is opened by its own name relative to
/// the one before it (NtCreateFile with a root directory), as itself rather
/// than where it leads (FILE_OPEN_REPARSE_POINT), so a folder swapped for a
/// junction or a symbolic link between two steps is never gone through; the
/// file the same way. Renames, links and removals act on a handle (by
/// NtSetInformationFile, its new name relative to a folder held open), so
/// what's renamed or removed is what was opened.
#[cfg(windows)]
mod imp {
    use std::ffi::OsStr;
    use std::fs::File;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::path::Path;

    use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
    use windows_sys::Wdk::Storage::FileSystem::{
        FILE_CREATE, FILE_DIRECTORY_FILE, FILE_DISPOSITION_DELETE, FILE_DISPOSITION_IGNORE_READONLY_ATTRIBUTE,
        FILE_DISPOSITION_INFORMATION, FILE_DISPOSITION_INFORMATION_EX, FILE_DISPOSITION_POSIX_SEMANTICS, FILE_INFORMATION_CLASS,
        FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_IF, FILE_OPEN_REPARSE_POINT, FILE_RENAME_INFORMATION, FILE_RENAME_POSIX_SEMANTICS,
        FILE_RENAME_REPLACE_IF_EXISTS, FILE_SYNCHRONOUS_IO_NONALERT, FileDispositionInformation, FileDispositionInformationEx,
        FileLinkInformation, FileRenameInformation, FileRenameInformationEx, NtCreateFile, NtSetInformationFile,
    };
    use windows_sys::Win32::Foundation::{
        NTSTATUS, OBJ_CASE_INSENSITIVE, RtlNtStatusToDosError, STATUS_FILE_IS_A_DIRECTORY, STATUS_INVALID_INFO_CLASS,
        STATUS_INVALID_PARAMETER, STATUS_NOT_A_DIRECTORY, STATUS_NOT_SUPPORTED, STATUS_OBJECT_NAME_COLLISION, UNICODE_STRING,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
        FILE_ID_INFO, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE,
        FILE_WRITE_DATA, FileAttributeTagInfo, FileIdInfo, GetFileInformationByHandle, GetFileInformationByHandleEx, SYNCHRONIZE,
    };
    use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

    use super::{How, OwnFolder, not_own};

    const FOLDER: u32 = FILE_LIST_DIRECTORY | FILE_TRAVERSE;
    const SHARE: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    /// A reparse tag that names another file or folder (a symbolic link, a
    /// junction, a mount point), as IsReparseTagNameSurrogate tells; other
    /// reparse points (a cloud file's placeholder) stand for themselves.
    const NAME_SURROGATE: u32 = 0x2000_0000;
    /// FILE_GENERIC_WRITE without FILE_WRITE_DATA: every write goes at the
    /// end, as O_APPEND.
    const APPEND: u32 = FILE_GENERIC_WRITE & !FILE_WRITE_DATA;

    fn error(status: NTSTATUS) -> io::Error {
        // SAFETY: a plain conversion of a status code.
        io::Error::from_raw_os_error(unsafe { RtlNtStatusToDosError(status) } as i32)
    }

    /// `part` as NtCreateFile takes a name: refused when it names a stream
    /// (`file:stream`), which isn't a file of the folder's own.
    fn wide(part: &OsStr, path: &Path) -> io::Result<Vec<u16>> {
        let name: Vec<u16> = part.encode_wide().collect();
        if name.is_empty() || name.contains(&u16::from(b':')) || name.contains(&0) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{} isn't a plain file's path", path.display())));
        }
        Ok(name)
    }

    /// `name` opened in the folder `at`, with `access` (and always
    /// SYNCHRONIZE and FILE_READ_ATTRIBUTES), for synchronous I/O, as std's
    /// File does it.
    fn open_at(at: &OwnedHandle, name: &[u16], access: u32, disposition: u32, options: u32) -> Result<OwnedHandle, NTSTATUS> {
        let bytes = u16::try_from(size_of_val(name)).map_err(|_| STATUS_INVALID_PARAMETER)?;
        let object = UNICODE_STRING { Length: bytes, MaximumLength: bytes, Buffer: name.as_ptr().cast_mut() };
        let attributes = OBJECT_ATTRIBUTES {
            Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
            RootDirectory: at.as_raw_handle(),
            ObjectName: &raw const object,
            Attributes: OBJ_CASE_INSENSITIVE,
            SecurityDescriptor: std::ptr::null(),
            SecurityQualityOfService: std::ptr::null(),
        };
        let mut handle = std::ptr::null_mut();
        // SAFETY: an all-zero status block is valid to write over.
        let mut status_block: IO_STATUS_BLOCK = unsafe { std::mem::zeroed() };
        // SAFETY: the attributes point at a name and a folder handle that
        // outlive the call; the handle is written only on success.
        let status = unsafe {
            NtCreateFile(
                &raw mut handle,
                access | SYNCHRONIZE | FILE_READ_ATTRIBUTES,
                &raw const attributes,
                &raw mut status_block,
                std::ptr::null(),
                FILE_ATTRIBUTE_NORMAL,
                SHARE,
                disposition,
                options | FILE_SYNCHRONOUS_IO_NONALERT,
                std::ptr::null(),
                0,
            )
        };
        if status < 0 {
            return Err(status);
        }
        // SAFETY: a handle the call just gave us, owned from here.
        Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
    }

    /// The folder at `path`, by its full path: as itself, or, `follow`,
    /// where it leads.
    fn open_path(path: &Path, follow: bool) -> io::Result<OwnedHandle> {
        let flags = if follow { FILE_FLAG_BACKUP_SEMANTICS } else { FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT };
        let folder = std::fs::OpenOptions::new()
            .access_mode(FOLDER | FILE_READ_ATTRIBUTES | SYNCHRONIZE)
            .share_mode(SHARE)
            .custom_flags(flags)
            .open(path)?;
        Ok(folder.into())
    }

    fn attribute_tag(handle: &OwnedHandle) -> io::Result<FILE_ATTRIBUTE_TAG_INFO> {
        let mut info = FILE_ATTRIBUTE_TAG_INFO::default();
        // SAFETY: an open handle and a structure of the class asked for.
        let done = unsafe {
            GetFileInformationByHandleEx(handle.as_raw_handle(), FileAttributeTagInfo, (&raw mut info).cast(), size_of_val(&info) as u32)
        };
        if done == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(info)
    }

    fn file_id(handle: &OwnedHandle) -> io::Result<(u64, [u8; 16])> {
        let mut info = FILE_ID_INFO::default();
        // SAFETY: an open handle and a structure of the class asked for.
        let done =
            unsafe { GetFileInformationByHandleEx(handle.as_raw_handle(), FileIdInfo, (&raw mut info).cast(), size_of_val(&info) as u32) };
        if done == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((info.VolumeSerialNumber, info.FileId.Identifier))
    }

    /// `opened`, a name opened as itself, refused when it's a link (a
    /// symbolic link, a junction, a mount point). Another reparse point
    /// (a cloud file's placeholder) is opened `again`, followed, so it acts
    /// as the file it stands for, and kept only if that's the same file.
    fn as_itself(opened: OwnedHandle, again: impl FnOnce() -> io::Result<OwnedHandle>, path: &Path) -> io::Result<OwnedHandle> {
        let tag = attribute_tag(&opened)?;
        if tag.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
            return Ok(opened);
        }
        if tag.ReparseTag & NAME_SURROGATE != 0 {
            return Err(not_own(path));
        }
        let followed = again()?;
        if file_id(&followed)? != file_id(&opened)? {
            return Err(not_own(path));
        }
        Ok(followed)
    }

    /// The folder holding `path`, held open, and `path`'s last name; the
    /// folders on the way made when `make`.
    fn parent(folder: &OwnFolder, path: &Path, make: bool) -> io::Result<(OwnedHandle, Vec<u16>)> {
        let parts = folder.parts(path)?;
        let Some((last, between)) = parts.split_last() else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{} is the folder itself", path.display())));
        };
        let name = wide(last, path)?;
        Ok((walk(folder, path, between, make)?, name))
    }

    /// The root, then each of `parts` in turn, each opened as itself
    /// relative to the one before; made when missing and `make`.
    fn walk(folder: &OwnFolder, path: &Path, parts: &[&OsStr], make: bool) -> io::Result<OwnedHandle> {
        let opened = match open_path(&folder.root, false) {
            // The root is Claktory's to make, where no agent writes.
            Err(error) if make && error.kind() == io::ErrorKind::NotFound => {
                std::fs::create_dir_all(&folder.root)?;
                open_path(&folder.root, false)
            }
            other => other,
        }?;
        let mut held = as_itself(opened, || open_path(&folder.root, true), &folder.root)?;
        if attribute_tag(&held)?.FileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
            return Err(not_own(&folder.root));
        }
        let refused = |status| if status == STATUS_NOT_A_DIRECTORY { not_own(path) } else { error(status) };
        for part in parts {
            let name = wide(part, path)?;
            let disposition = if make { FILE_OPEN_IF } else { FILE_OPEN };
            let opened = open_at(&held, &name, FOLDER, disposition, FILE_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT).map_err(refused)?;
            let next = as_itself(opened, || open_at(&held, &name, FOLDER, FILE_OPEN, FILE_DIRECTORY_FILE).map_err(refused), path)?;
            held = next;
        }
        Ok(held)
    }

    /// A plain file with no other name, or the reason it isn't one.
    fn only_name(handle: OwnedHandle, path: &Path) -> io::Result<File> {
        // SAFETY: an all-zero structure is valid to write over.
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: an open handle and a structure of the type asked for.
        if unsafe { GetFileInformationByHandle(handle.as_raw_handle(), &raw mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0 || info.nNumberOfLinks != 1 {
            return Err(not_own(path));
        }
        Ok(File::from(handle))
    }

    pub(super) fn open(folder: &OwnFolder, path: &Path, how: How, _mode: Option<u32>) -> io::Result<File> {
        let creates = matches!(how, How::ReadWriteOrCreate | How::AppendOrCreate | How::CreateNew);
        let (held, name) = parent(folder, path, creates)?;
        let (access, disposition) = match how {
            How::Read => (FILE_GENERIC_READ, FILE_OPEN),
            How::ReadWrite => (FILE_GENERIC_READ | FILE_GENERIC_WRITE, FILE_OPEN),
            How::ReadWriteOrCreate => (FILE_GENERIC_READ | FILE_GENERIC_WRITE, FILE_OPEN_IF),
            How::Append => (APPEND, FILE_OPEN),
            How::AppendOrCreate => (APPEND, FILE_OPEN_IF),
            How::CreateNew => (APPEND, FILE_CREATE),
        };
        let refused = |status| if status == STATUS_FILE_IS_A_DIRECTORY { not_own(path) } else { error(status) };
        let opened = open_at(&held, &name, access, disposition, FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT).map_err(refused)?;
        let file = as_itself(opened, || open_at(&held, &name, access, FILE_OPEN, FILE_NON_DIRECTORY_FILE).map_err(refused), path)?;
        only_name(file, path)
    }

    pub(super) fn create_dir_all(folder: &OwnFolder, path: &Path) -> io::Result<()> {
        let parts = folder.parts(path)?;
        walk(folder, path, &parts, true).map(drop)
    }

    /// Sets a name's information of `class` (a FILE_RENAME_INFORMATION's
    /// layout, as FILE_LINK_INFORMATION's is) on `file`: `name` in the
    /// folder `at`.
    fn set_name(file: &OwnedHandle, class: FILE_INFORMATION_CLASS, flags: u32, at: &OwnedHandle, name: &[u16]) -> Result<(), NTSTATUS> {
        let size = std::mem::offset_of!(FILE_RENAME_INFORMATION, FileName) + size_of_val(name);
        let mut buffer = vec![0u64; size.div_ceil(8).max(size_of::<FILE_RENAME_INFORMATION>().div_ceil(8))];
        let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFORMATION>();
        // SAFETY: the buffer is aligned for the structure and holds it and
        // the name after its fixed part.
        unsafe {
            (&raw mut (*info).Anonymous.Flags).write(flags);
            (&raw mut (*info).RootDirectory).write(at.as_raw_handle());
            (&raw mut (*info).FileNameLength).write(size_of_val(name) as u32);
            std::ptr::copy_nonoverlapping(name.as_ptr(), (&raw mut (*info).FileName).cast::<u16>(), name.len());
        }
        // SAFETY: an all-zero status block is valid to write over.
        let mut status_block: IO_STATUS_BLOCK = unsafe { std::mem::zeroed() };
        // SAFETY: an open handle and a structure of the class given, `size`
        // bytes long.
        let status =
            unsafe { NtSetInformationFile(file.as_raw_handle(), &raw mut status_block, buffer.as_ptr().cast(), size as u32, class) };
        if status < 0 { Err(status) } else { Ok(()) }
    }

    /// Renames the open `file` to `name` in the folder `at`, replacing what
    /// is there (a link itself, never what it leads to), even while open
    /// elsewhere, where the disk allows.
    fn rename_to(file: &OwnedHandle, at: &OwnedHandle, name: &[u16]) -> io::Result<()> {
        let posix = FILE_RENAME_REPLACE_IF_EXISTS | FILE_RENAME_POSIX_SEMANTICS;
        match set_name(file, FileRenameInformationEx, posix, at, name) {
            Err(STATUS_INVALID_INFO_CLASS | STATUS_INVALID_PARAMETER | STATUS_NOT_SUPPORTED) => {
                set_name(file, FileRenameInformation, FILE_RENAME_REPLACE_IF_EXISTS, at, name)
            }
            other => other,
        }
        .map_err(error)
    }

    /// Removes the open `file` (a link itself, never what it leads to).
    fn delete(file: &OwnedHandle) -> io::Result<()> {
        let posix = FILE_DISPOSITION_INFORMATION_EX {
            Flags: FILE_DISPOSITION_DELETE | FILE_DISPOSITION_POSIX_SEMANTICS | FILE_DISPOSITION_IGNORE_READONLY_ATTRIBUTE,
        };
        let set = |class, info: *const std::ffi::c_void, size: usize| {
            // SAFETY: an all-zero status block is valid to write over.
            let mut status_block: IO_STATUS_BLOCK = unsafe { std::mem::zeroed() };
            // SAFETY: an open handle and a structure of the class given.
            unsafe { NtSetInformationFile(file.as_raw_handle(), &raw mut status_block, info, size as u32, class) }
        };
        let mut status = set(FileDispositionInformationEx, (&raw const posix).cast(), size_of_val(&posix));
        if matches!(status, STATUS_INVALID_INFO_CLASS | STATUS_INVALID_PARAMETER | STATUS_NOT_SUPPORTED) {
            let plain = FILE_DISPOSITION_INFORMATION { DeleteFile: true };
            status = set(FileDispositionInformation, (&raw const plain).cast(), size_of_val(&plain));
        }
        if status < 0 { Err(error(status)) } else { Ok(()) }
    }

    /// `name` in the folder `at`, opened as itself to be renamed, linked or
    /// removed.
    fn open_name(at: &OwnedHandle, name: &[u16]) -> io::Result<OwnedHandle> {
        open_at(at, name, DELETE, FILE_OPEN, FILE_OPEN_REPARSE_POINT).map_err(error)
    }

    pub(super) fn replace_with(
        folder: &OwnFolder,
        path: &Path,
        _mode: Option<u32>,
        write: impl FnOnce(&mut File) -> io::Result<()>,
    ) -> io::Result<()> {
        let (held, name) = parent(folder, path, true)?;
        loop {
            let mut tmp = name.clone();
            tmp.extend(format!(".{:016x}.tmp", rand::random::<u64>()).encode_utf16());
            let options = FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT;
            let handle = match open_at(&held, &tmp, FILE_GENERIC_WRITE | DELETE, FILE_CREATE, options) {
                Ok(handle) => handle,
                Err(STATUS_OBJECT_NAME_COLLISION) => continue,
                Err(status) => return Err(error(status)),
            };
            let mut file = File::from(handle);
            let written = write(&mut file);
            let handle = OwnedHandle::from(file);
            let written = written.and_then(|()| rename_to(&handle, &held, &name));
            if written.is_err() {
                let _ = delete(&handle);
            }
            return written;
        }
    }

    pub(super) fn move_in(folder: &OwnFolder, from: &Path, to: &Path) -> io::Result<()> {
        let source: OwnedHandle = std::fs::OpenOptions::new()
            .access_mode(DELETE | SYNCHRONIZE | FILE_READ_ATTRIBUTES)
            .share_mode(SHARE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(from)?
            .into();
        let (to_folder, to_name) = parent(folder, to, true)?;
        rename_to(&source, &to_folder, &to_name)
    }

    pub(super) fn move_out(folder: &OwnFolder, from: &Path, to: &Path) -> io::Result<()> {
        let (from_folder, from_name) = parent(folder, from, false)?;
        let (Some(target), Some(to_name)) = (to.parent(), to.file_name()) else {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        };
        let source = open_name(&from_folder, &from_name)?;
        rename_to(&source, &open_path(target, true)?, &wide(to_name, to)?)
    }

    pub(super) fn rename(folder: &OwnFolder, from: &Path, to: &Path) -> io::Result<()> {
        let (from_folder, from_name) = parent(folder, from, false)?;
        let (to_folder, to_name) = parent(folder, to, true)?;
        rename_to(&open_name(&from_folder, &from_name)?, &to_folder, &to_name)
    }

    pub(super) fn hard_link(folder: &OwnFolder, from: &Path, to: &Path) -> io::Result<()> {
        let (from_folder, from_name) = parent(folder, from, false)?;
        let (to_folder, to_name) = parent(folder, to, true)?;
        let source = open_name(&from_folder, &from_name)?;
        set_name(&source, FileLinkInformation, 0, &to_folder, &to_name).map_err(error)
    }

    pub(super) fn remove_file(folder: &OwnFolder, path: &Path) -> io::Result<()> {
        let (held, name) = parent(folder, path, false)?;
        let target = open_name(&held, &name)?;
        let attributes = attribute_tag(&target)?.FileAttributes;
        if attributes & FILE_ATTRIBUTE_DIRECTORY != 0 && attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
            return Err(io::Error::new(io::ErrorKind::IsADirectory, format!("{} is a folder", path.display())));
        }
        delete(&target)
    }
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;

    fn folder(name: &str) -> (PathBuf, OwnFolder, PathBuf) {
        let base = std::env::temp_dir().join(format!("own-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("agents/ana");
        std::fs::create_dir_all(&root).unwrap();
        let person = base.join("profile");
        std::fs::write(&person, "the person's\n").unwrap();
        (base, OwnFolder::new(&root), person)
    }

    fn kept(person: &Path) {
        assert_eq!(std::fs::read_to_string(person).unwrap(), "the person's\n", "written through a link");
    }

    #[test]
    fn no_open_goes_through_a_link_at_the_file() {
        let (base, own, person) = folder("file");
        let log = own.root().join("tasks/task-1.log");
        own.create_dir_all(log.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&person, &log).unwrap();
        for how in [How::Read, How::ReadWrite, How::Append, How::AppendOrCreate, How::CreateNew] {
            let error = own.open(&log, how).expect_err("a link");
            assert!(matches!(error.kind(), io::ErrorKind::InvalidInput | io::ErrorKind::AlreadyExists), "{how:?}: {error}");
        }
        std::fs::remove_file(&log).unwrap();
        std::fs::hard_link(&person, &log).unwrap();
        for how in [How::Read, How::ReadWrite, How::Append, How::AppendOrCreate] {
            assert_eq!(own.open(&log, how).expect_err("another name").kind(), io::ErrorKind::InvalidInput, "{how:?}");
        }
        kept(&person);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_socket_replaces_a_link_at_its_name_and_never_binds_through_a_linked_folder() {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        // Short: a socket's whole path has room for about a hundred bytes.
        let base = PathBuf::from(format!("/tmp/of-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let own = OwnFolder::new(base.join("a"));
        let elsewhere = base.join("e");
        std::fs::create_dir_all(own.root()).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        let person = base.join("p");
        std::fs::write(&person, "the person's\n").unwrap();
        let socket = own.root().join("d.sock");
        std::os::unix::fs::symlink(&person, &socket).unwrap();

        let (_listener, (_, inode)) = own.bind(&socket).expect("bound");
        let made = std::fs::symlink_metadata(&socket).unwrap();
        assert!(made.file_type().is_socket() && made.ino() == inode, "the socket isn't at its name");
        kept(&person);

        std::os::unix::fs::symlink(&elsewhere, own.root().join("run")).unwrap();
        assert_eq!(own.bind(&own.root().join("run/d.sock")).expect_err("a linked folder").kind(), io::ErrorKind::InvalidInput);
        assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0, "a socket was bound through a linked folder");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn no_folder_on_the_way_is_a_link() {
        let (base, own, person) = folder("folder");
        let elsewhere = base.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("m1.log"), "the person's\n").unwrap();
        std::os::unix::fs::symlink(&elsewhere, own.root().join("monitors")).unwrap();
        let log = own.root().join("monitors/m1.log");
        for how in [How::Read, How::Append, How::AppendOrCreate, How::CreateNew] {
            assert_eq!(own.open(&log, how).expect_err("a linked folder").kind(), io::ErrorKind::InvalidInput, "{how:?}");
        }
        assert!(own.create_dir_all(&own.root().join("monitors/deeper")).is_err());
        assert!(own.replace(&log, b"Claktory's", None).is_err());
        assert!(own.remove_file(&log).is_err());
        kept(&elsewhere.join("m1.log"));
        assert!(!elsewhere.join("deeper").exists());
        kept(&person);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_replaced_file_replaces_a_link_and_leaves_what_it_led_to() {
        let (base, own, person) = folder("replace");
        let pruned = own.root().join("tasks/pruned");
        own.create_dir_all(pruned.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&person, &pruned).unwrap();
        own.replace(&pruned, b"4\n", None).unwrap();
        assert!(!std::fs::symlink_metadata(&pruned).unwrap().file_type().is_symlink());
        assert_eq!(own.read_to_string(&pruned).unwrap(), "4\n");
        kept(&person);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_pipe_at_a_files_name_is_refused_without_waiting() {
        let (base, own, _) = folder("fifo");
        let log = own.root().join("m1.log");
        let name = std::ffi::CString::new(log.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: a valid C string.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        for how in [How::Read, How::ReadWrite, How::ReadWriteOrCreate, How::AppendOrCreate] {
            assert!(own.open(&log, how).is_err(), "{how:?}");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_folder_removed_or_moved_never_takes_what_a_link_leads_to() {
        let (base, own, person) = folder("remove");
        let elsewhere = base.join("elsewhere");
        std::fs::create_dir_all(elsewhere.join("1732")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, own.root().join("branches")).unwrap();
        assert!(own.remove_dir_all(&own.root().join("branches/1732")).is_err());
        assert!(own.hard_link(&own.root().join("branches/1732"), &own.root().join("x")).is_err());
        assert!(own.move_out(&own.root().join("branches/1732"), &base.join("trash")).is_err());
        assert!(elsewhere.join("1732").is_dir());
        std::os::unix::fs::symlink(&person, own.root().join("segment-0001.jsonl")).unwrap();
        assert!(own.hard_link(&own.root().join("segment-0001.jsonl"), &own.root().join("copy")).is_ok());
        assert!(std::fs::symlink_metadata(own.root().join("copy")).unwrap().file_type().is_symlink(), "linked what the link leads to");
        kept(&person);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn its_own_files_open_as_asked() {
        let (base, own, _) = folder("own");
        let log = own.root().join("uploads/.partial/up-1");
        own.create_new(&log, 0o600).unwrap();
        std::io::Write::write_all(&mut own.open(&log, How::Append).unwrap(), b"one ").unwrap();
        std::io::Write::write_all(&mut own.open(&log, How::AppendOrCreate).unwrap(), b"two").unwrap();
        assert_eq!(own.read_to_string(&log).unwrap(), "one two");
        assert_eq!(own.create_new(&log, 0o600).expect_err("there").kind(), io::ErrorKind::AlreadyExists);
        let to = own.root().join("uploads/2026-11-29/photo.png");
        own.rename(&log, &to).unwrap();
        assert_eq!(own.read_to_string(&to).unwrap(), "one two");
        own.remove_file(&to).unwrap();
        assert!(own.open(&own.root().join("../profile"), How::Read).is_err(), "outside");
        let _ = std::fs::remove_dir_all(&base);
    }
}

#[cfg(test)]
#[cfg(windows)]
mod windows_tests {
    use super::*;

    fn folder(name: &str) -> (PathBuf, OwnFolder, PathBuf) {
        let base = std::env::temp_dir().join(format!("own-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("agents").join("ana");
        std::fs::create_dir_all(&root).unwrap();
        let person = base.join("profile");
        std::fs::write(&person, "the person's\n").unwrap();
        (base, OwnFolder::new(&root), person)
    }

    fn kept(person: &Path) {
        assert_eq!(std::fs::read_to_string(person).unwrap(), "the person's\n", "written through a link");
    }

    /// A junction: Windows lets anyone make one, where a symbolic link
    /// needs Developer Mode or a privilege.
    fn junction(at: &Path, to: &Path) {
        let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(at).arg(to).output().unwrap();
        assert!(made.status.success(), "mklink: {}", String::from_utf8_lossy(&made.stderr));
    }

    /// The two links a folder on the way can be swapped for.
    #[derive(Clone, Copy, Debug)]
    enum FolderLink {
        Junction,
        Symbolic,
    }

    impl FolderLink {
        const BOTH: [FolderLink; 2] = [FolderLink::Junction, FolderLink::Symbolic];

        fn make(self, at: &Path, to: &Path) {
            match self {
                FolderLink::Junction => junction(at, to),
                FolderLink::Symbolic => std::os::windows::fs::symlink_dir(to, at).unwrap(),
            }
        }
    }

    #[test]
    fn no_open_goes_through_a_link_at_the_file() {
        let (base, own, person) = folder("file");
        let log = own.root().join("tasks").join("task-1.log");
        own.create_dir_all(log.parent().unwrap()).unwrap();
        std::os::windows::fs::symlink_file(&person, &log).unwrap();
        for how in [How::Read, How::ReadWrite, How::ReadWriteOrCreate, How::Append, How::AppendOrCreate, How::CreateNew] {
            let error = own.open(&log, how).expect_err("a link");
            assert!(matches!(error.kind(), io::ErrorKind::InvalidInput | io::ErrorKind::AlreadyExists), "{how:?}: {error}");
        }
        std::fs::remove_file(&log).unwrap();
        junction(&log, &base);
        for how in [How::Read, How::ReadWrite, How::ReadWriteOrCreate, How::Append, How::AppendOrCreate, How::CreateNew] {
            let error = own.open(&log, how).expect_err("a junction");
            assert!(matches!(error.kind(), io::ErrorKind::InvalidInput | io::ErrorKind::AlreadyExists), "{how:?}: {error}");
        }
        std::fs::remove_dir(&log).unwrap();
        std::fs::hard_link(&person, &log).unwrap();
        for how in [How::Read, How::ReadWrite, How::ReadWriteOrCreate, How::Append, How::AppendOrCreate] {
            assert_eq!(own.open(&log, how).expect_err("another name").kind(), io::ErrorKind::InvalidInput, "{how:?}");
        }
        kept(&person);
        assert!(base.join("profile").is_file());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn no_folder_on_the_way_is_a_link() {
        let (base, own, person) = folder("folder");
        let elsewhere = base.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("m1.log"), "the person's\n").unwrap();
        let monitors = own.root().join("monitors");
        for link in FolderLink::BOTH {
            link.make(&monitors, &elsewhere);
            let log = monitors.join("m1.log");
            for how in [How::Read, How::Append, How::AppendOrCreate, How::CreateNew] {
                assert_eq!(own.open(&log, how).expect_err("a link").kind(), io::ErrorKind::InvalidInput, "{link:?}, {how:?}");
            }
            assert!(own.create_dir_all(&monitors.join("deeper")).is_err(), "{link:?}");
            assert!(own.replace(&log, b"Claktory's", None).is_err(), "{link:?}");
            assert!(own.remove_file(&log).is_err(), "{link:?}");
            assert!(own.rename(&log, &own.root().join("taken")).is_err(), "{link:?}");
            assert!(own.rename(&own.root().join("taken"), &log).is_err(), "{link:?}");
            kept(&elsewhere.join("m1.log"));
            assert!(!elsewhere.join("deeper").exists(), "{link:?}");
            std::fs::remove_dir(&monitors).unwrap();
        }
        // A file where a folder on the way should be.
        std::fs::write(&monitors, "").unwrap();
        assert_eq!(own.open(&monitors.join("m1.log"), How::AppendOrCreate).expect_err("a file").kind(), io::ErrorKind::InvalidInput);
        kept(&person);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn its_own_folder_is_never_a_link_either() {
        let (base, _, person) = folder("root");
        let elsewhere = base.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("m1.log"), "the person's\n").unwrap();
        let root = base.join("agents").join("bo");
        for link in FolderLink::BOTH {
            link.make(&root, &elsewhere);
            let own = OwnFolder::new(&root);
            assert_eq!(own.open(&root.join("m1.log"), How::Append).expect_err("a link").kind(), io::ErrorKind::InvalidInput, "{link:?}");
            assert!(own.replace(&root.join("m1.log"), b"Claktory's", None).is_err(), "{link:?}");
            kept(&elsewhere.join("m1.log"));
            std::fs::remove_dir(&root).unwrap();
        }
        kept(&person);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_replaced_file_replaces_a_link_and_leaves_what_it_led_to() {
        let (base, own, person) = folder("replace");
        let pruned = own.root().join("tasks").join("pruned");
        own.create_dir_all(pruned.parent().unwrap()).unwrap();
        std::os::windows::fs::symlink_file(&person, &pruned).unwrap();
        own.replace(&pruned, b"4\n", None).unwrap();
        assert!(!std::fs::symlink_metadata(&pruned).unwrap().file_type().is_symlink());
        assert_eq!(own.read_to_string(&pruned).unwrap(), "4\n");
        // Replaced again while it's open, as a reader may hold it.
        let reading = own.open(&pruned, How::Read).unwrap();
        own.replace(&pruned, b"5\n", None).unwrap();
        drop(reading);
        assert_eq!(own.read_to_string(&pruned).unwrap(), "5\n");
        let renamed = own.root().join("tasks").join("renamed");
        std::os::windows::fs::symlink_file(&person, &renamed).unwrap();
        own.rename(&pruned, &renamed).unwrap();
        assert_eq!(own.read_to_string(&renamed).unwrap(), "5\n");
        kept(&person);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_folder_at_a_files_name_is_refused() {
        let (base, own, _) = folder("dir");
        let log = own.root().join("m1.log");
        std::fs::create_dir(&log).unwrap();
        for how in [How::Read, How::ReadWrite, How::ReadWriteOrCreate, How::AppendOrCreate] {
            assert_eq!(own.open(&log, how).expect_err("a folder").kind(), io::ErrorKind::InvalidInput, "{how:?}");
        }
        assert!(own.remove_file(&log).is_err());
        assert!(log.is_dir());
        assert!(own.open(&own.root().join("m1.log:hidden"), How::AppendOrCreate).is_err(), "a stream");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_folder_removed_or_moved_never_takes_what_a_link_leads_to() {
        let (base, own, person) = folder("remove");
        let elsewhere = base.join("elsewhere");
        std::fs::create_dir_all(elsewhere.join("1732")).unwrap();
        let branches = own.root().join("branches");
        for link in FolderLink::BOTH {
            link.make(&branches, &elsewhere);
            assert!(own.remove_dir_all(&branches.join("1732")).is_err(), "{link:?}");
            assert!(own.hard_link(&branches.join("1732"), &own.root().join("x")).is_err(), "{link:?}");
            assert!(own.move_out(&branches.join("1732"), &base.join("trash")).is_err(), "{link:?}");
            assert!(elsewhere.join("1732").is_dir(), "{link:?}");
            // The link itself is what goes.
            own.remove_dir_all(&branches).unwrap();
            assert!(!branches.exists() && elsewhere.join("1732").is_dir(), "{link:?}");
        }
        let segment = own.root().join("segment-0001.jsonl");
        std::os::windows::fs::symlink_file(&person, &segment).unwrap();
        own.hard_link(&segment, &own.root().join("copy")).unwrap();
        assert!(std::fs::symlink_metadata(own.root().join("copy")).unwrap().file_type().is_symlink(), "linked what the link leads to");
        own.remove_file(&segment).unwrap();
        assert!(std::fs::symlink_metadata(&segment).is_err());
        kept(&person);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn its_own_files_open_as_asked() {
        let (base, own, _) = folder("own");
        let log = own.root().join("uploads").join(".partial").join("up-1");
        own.create_new(&log, 0o600).unwrap();
        std::io::Write::write_all(&mut own.open(&log, How::Append).unwrap(), b"one ").unwrap();
        std::io::Write::write_all(&mut own.open(&log, How::AppendOrCreate).unwrap(), b"two").unwrap();
        assert_eq!(own.read_to_string(&log).unwrap(), "one two");
        assert_eq!(own.create_new(&log, 0o600).expect_err("there").kind(), io::ErrorKind::AlreadyExists);
        let mut both = own.open(&log, How::ReadWrite).unwrap();
        std::io::Write::write_all(&mut both, b"ONE").unwrap();
        drop(both);
        assert_eq!(own.read_to_string(&log).unwrap(), "ONE two");
        let to = own.root().join("uploads").join("2026-11-29").join("photo.png");
        own.rename(&log, &to).unwrap();
        assert_eq!(own.read_to_string(&to).unwrap(), "ONE two");
        assert_eq!(own.read(&log).expect_err("moved").kind(), io::ErrorKind::NotFound);
        own.replace(&to, b"new", None).unwrap();
        assert_eq!(own.read_to_string(&to).unwrap(), "new");
        let outside = base.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        own.move_out(&to, &outside.join("photo.png")).unwrap();
        own.move_in(&outside.join("photo.png"), &own.root().join("back").join("photo.png")).unwrap();
        assert_eq!(own.read_to_string(&own.root().join("back").join("photo.png")).unwrap(), "new");
        own.hard_link(&own.root().join("back").join("photo.png"), &own.root().join("twin.png")).unwrap();
        assert_eq!(own.read(&own.root().join("twin.png")).expect_err("two names").kind(), io::ErrorKind::InvalidInput);
        own.remove_file(&own.root().join("twin.png")).unwrap();
        assert_eq!(own.read_to_string(&own.root().join("back").join("photo.png")).unwrap(), "new");
        own.remove_dir_all(&own.root().join("uploads")).unwrap();
        assert!(!own.root().join("uploads").exists());
        assert!(own.open(&own.root().join("..").join("profile"), How::Read).is_err(), "outside");
        let _ = std::fs::remove_dir_all(&base);
    }
}
