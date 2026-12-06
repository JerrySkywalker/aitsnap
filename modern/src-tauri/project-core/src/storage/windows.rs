// SPDX-License-Identifier: Apache-2.0

use super::{ProjectError, validate_component};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Write},
    mem::{offset_of, size_of},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::{AsRawHandle, FromRawHandle},
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr::{null, null_mut},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use windows_sys::{
    Wdk::{
        Foundation::OBJECT_ATTRIBUTES,
        Storage::FileSystem::{
            FILE_CREATE, FILE_DIRECTORY_FILE, FILE_DISPOSITION_INFORMATION, FILE_OPEN,
            FILE_OPEN_IF, FILE_OPEN_REPARSE_POINT, FILE_SYNCHRONOUS_IO_NONALERT,
            FileDispositionInformation, FileRenameInformation, NtCreateFile, NtSetInformationFile,
        },
    },
    Win32::{
        Foundation::{
            ERROR_NO_MORE_FILES, HANDLE, OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE,
            RtlNtStatusToDosError, UNICODE_STRING,
        },
        Security::SECURITY_DESCRIPTOR,
        Storage::FileSystem::{
            DELETE, FILE_ATTRIBUTE_NORMAL, FILE_ID_BOTH_DIR_INFO, FILE_LIST_DIRECTORY,
            FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE,
            FILE_WRITE_DATA, FileIdBothDirectoryInfo, FileIdBothDirectoryRestartInfo,
            GetFileInformationByHandleEx, QueryDosDeviceW, SYNCHRONIZE,
        },
        System::IO::IO_STATUS_BLOCK,
    },
};

#[path = "windows/report_destination.rs"]
pub(in crate::storage) mod report_destination;

const DIRECTORY_ACCESS: u32 = FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY | FILE_TRAVERSE;
const NORMAL_SHARE: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE;
const MAX_NAME_UNITS: usize = 255;
const DIRECTORY_BUFFER_BYTES: usize = 65_536;
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
pub struct Directory {
    handle: File,
    path: PathBuf,
    _parent: Option<Arc<Directory>>,
    listing: Mutex<()>,
}

impl Directory {
    pub fn open(path: &Path, allow_create: bool) -> Result<Arc<Self>, ProjectError> {
        if !path.is_absolute() {
            return Err(ProjectError::Invalid("choose an absolute local directory"));
        }
        let mut components = path.components().peekable();
        let Some(Component::Prefix(prefix)) = components.next() else {
            return Err(ProjectError::Invalid("choose an absolute local directory"));
        };
        let drive = match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => letter.to_ascii_uppercase(),
            _ => {
                return Err(ProjectError::Invalid(
                    "network and device paths are outside the local workspace",
                ));
            }
        };
        if components.next() != Some(Component::RootDir) {
            return Err(ProjectError::Invalid("choose an absolute local directory"));
        }
        // Validate every component before using any of them.
        for component in components.clone() {
            match component {
                Component::Normal(name) => validate_component(name)?,
                _ => {
                    return Err(ProjectError::Invalid(
                        "directory traversal is not supported",
                    ));
                }
            }
        }

        let native_root = physical_root(drive)?;
        let handle = open_native(
            None,
            &native_root,
            DIRECTORY_ACCESS,
            NORMAL_SHARE,
            FILE_OPEN,
            FILE_OPEN_REPARSE_POINT,
        )?;
        let mut current = Arc::new(Self::from_handle(
            handle,
            PathBuf::from(format!("{}:\\", char::from(drive))),
            None,
        )?);
        while let Some(Component::Normal(name)) = components.next() {
            current = current.child(name, allow_create && components.peek().is_none())?;
        }
        Ok(current)
    }

    fn from_handle(
        handle: File,
        path: PathBuf,
        parent: Option<Arc<Self>>,
    ) -> Result<Self, ProjectError> {
        let status = handle.metadata()?;
        if !status.is_dir() || super::redirected(&status) {
            return Err(ProjectError::Invalid(
                "choose a real local directory without redirections",
            ));
        }
        Ok(Self {
            handle,
            path,
            _parent: parent,
            listing: Mutex::new(()),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn child(
        self: &Arc<Self>,
        name: &OsStr,
        allow_create: bool,
    ) -> Result<Arc<Self>, ProjectError> {
        validate_component(name)?;
        let relative = units(name)?;
        let open_existing = || {
            open_native(
                Some(&self.handle),
                &relative,
                DIRECTORY_ACCESS,
                NORMAL_SHARE,
                FILE_OPEN,
                FILE_OPEN_REPARSE_POINT,
            )
        };
        let handle = match open_existing() {
            Ok(handle) => handle,
            Err(error) if allow_create && error.kind() == io::ErrorKind::NotFound => {
                match open_native(
                    Some(&self.handle),
                    &relative,
                    DIRECTORY_ACCESS,
                    NORMAL_SHARE,
                    FILE_CREATE,
                    FILE_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
                ) {
                    Ok(handle) => handle,
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => open_existing()?,
                    Err(error) => return Err(error.into()),
                }
            }
            Err(error) => return Err(error.into()),
        };
        Ok(Arc::new(Self::from_handle(
            handle,
            self.path.join(name),
            Some(self.clone()),
        )?))
    }

    #[cfg(feature = "legacy-import")]
    pub(crate) fn create_import_stage(
        self: &Arc<Self>,
        name: &OsStr,
    ) -> Result<Arc<Self>, ProjectError> {
        validate_component(name)?;
        let relative = units(name)?;
        let handle = open_native(
            Some(&self.handle),
            &relative,
            DIRECTORY_ACCESS | DELETE,
            NORMAL_SHARE,
            FILE_CREATE,
            FILE_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        )?;
        Ok(Arc::new(Self::from_handle(
            handle,
            self.path.join(name),
            Some(self.clone()),
        )?))
    }

    #[cfg(feature = "legacy-import")]
    pub(crate) fn publish_import_stage(
        self: &Arc<Self>,
        stage: &Arc<Self>,
        name: &OsStr,
    ) -> Result<(), ProjectError> {
        validate_component(name)?;
        if !stage
            ._parent
            .as_ref()
            .is_some_and(|parent| Arc::ptr_eq(parent, self))
        {
            return Err(ProjectError::Invalid(
                "legacy stage is not bound to the selected parent",
            ));
        }
        rename_new(&stage.handle, &self.handle, &units(name)?)
    }

    pub fn open_file(&self, name: &OsStr) -> Result<File, ProjectError> {
        self.file(
            name,
            FILE_READ_DATA | FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ,
            FILE_OPEN,
        )
    }

    pub fn lock_file(&self, name: &OsStr) -> Result<File, ProjectError> {
        self.file(
            name,
            FILE_READ_DATA | FILE_READ_ATTRIBUTES | FILE_WRITE_DATA,
            NORMAL_SHARE,
            FILE_OPEN_IF,
        )
    }

    pub fn exists(&self, name: &OsStr) -> Result<bool, ProjectError> {
        validate_component(name)?;
        match open_native(
            Some(&self.handle),
            &units(name)?,
            FILE_READ_ATTRIBUTES,
            NORMAL_SHARE,
            FILE_OPEN,
            FILE_OPEN_REPARSE_POINT,
        ) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    fn file(
        &self,
        name: &OsStr,
        access: u32,
        share: u32,
        disposition: u32,
    ) -> Result<File, ProjectError> {
        validate_component(name)?;
        let file = open_native(
            Some(&self.handle),
            &units(name)?,
            access,
            share,
            disposition,
            FILE_OPEN_REPARSE_POINT,
        )?;
        super::check_regular_metadata(&file.metadata()?)?;
        Ok(file)
    }

    pub fn names(&self, maximum: usize) -> Result<Vec<OsString>, ProjectError> {
        // A shared handle's directory scan cursor must not be reused simultaneously.
        let _scan = self
            .listing
            .lock()
            .map_err(|_| ProjectError::Conflict("local directory scan is unavailable"))?;
        let mut buffer = vec![0u64; DIRECTORY_BUFFER_BYTES / size_of::<u64>()];
        // This aligned initialized buffer is kept alive for each call and parse.
        let bytes = unsafe {
            std::slice::from_raw_parts_mut(buffer.as_mut_ptr().cast::<u8>(), DIRECTORY_BUFFER_BYTES)
        };
        let mut output = Vec::new();
        let mut class = FileIdBothDirectoryRestartInfo;
        loop {
            bytes.fill(0);
            let ok = unsafe {
                GetFileInformationByHandleEx(
                    self.handle.as_raw_handle(),
                    class,
                    bytes.as_mut_ptr().cast(),
                    bytes.len() as u32,
                )
            };
            if ok == 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                    return Ok(output);
                }
                return Err(error.into());
            }
            read_names(bytes, maximum, &mut output)?;
            class = FileIdBothDirectoryInfo;
        }
    }

    pub fn publish(&self, name: &OsStr, bytes: &[u8]) -> Result<(), ProjectError> {
        self.publish_tracked(name, bytes).map(drop)
    }

    pub(crate) fn publish_tracked(&self, name: &OsStr, bytes: &[u8]) -> Result<File, ProjectError> {
        validate_component(name)?;
        let final_name = units(name)?;
        let mut stage = None;
        for _ in 0..16 {
            let seq = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
            let label: Vec<u16> = format!(".aitsnap-stage-{}-{seq}", std::process::id())
                .encode_utf16()
                .collect();
            match open_native(
                Some(&self.handle),
                &label,
                FILE_WRITE_DATA | FILE_READ_ATTRIBUTES | DELETE,
                0,
                FILE_CREATE,
                FILE_OPEN_REPARSE_POINT,
            ) {
                Ok(file) => {
                    stage = Some(file);
                    break;
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
        let mut stage = stage.ok_or(ProjectError::Conflict("local staging names are occupied"))?;
        let result = (|| -> Result<(), ProjectError> {
            stage.write_all(bytes)?;
            stage.sync_all()?;
            rename_new(&stage, &self.handle, &final_name)?;
            Ok(())
        })();
        if result.is_err() {
            discard_stage(&stage);
        }
        result.map(|()| stage)
    }

    #[cfg(feature = "legacy-import")]
    pub(crate) fn discard_import_file(file: &File) -> Result<(), ProjectError> {
        mark_for_deletion(file).map_err(ProjectError::from)
    }

    #[cfg(feature = "legacy-import")]
    pub(crate) fn discard_import_directory(&self) -> Result<(), ProjectError> {
        mark_for_deletion(&self.handle).map_err(ProjectError::from)
    }
}

fn physical_root(drive: u8) -> Result<Vec<u16>, ProjectError> {
    let label = [u16::from(drive), u16::from(b':'), 0];
    let mut mappings = [0u16; 2048];
    // Query the current DOS-device mapping, then open that verified kernel volume
    // directly. No later file operation resolves the drive letter again.
    let len =
        unsafe { QueryDosDeviceW(label.as_ptr(), mappings.as_mut_ptr(), mappings.len() as u32) };
    if len == 0 {
        return Err(io::Error::last_os_error().into());
    }
    let current = mappings[..len as usize]
        .split(|unit| *unit == 0)
        .next()
        .unwrap_or_default();
    let name = String::from_utf16(current)
        .map_err(|_| ProjectError::Invalid("unrecognized Windows volume mapping"))?;
    let Some(number) = name.strip_prefix(r"\Device\HarddiskVolume") else {
        return Err(ProjectError::Invalid(
            "the selected drive is not a directly mounted local disk",
        ));
    };
    if number.is_empty() || !number.bytes().all(|digit| digit.is_ascii_digit()) {
        return Err(ProjectError::Invalid(
            "the selected drive is not a directly mounted local disk",
        ));
    }
    Ok(name.encode_utf16().chain([u16::from(b'\\')]).collect())
}

fn units(name: &OsStr) -> Result<Vec<u16>, ProjectError> {
    let units: Vec<u16> = name.encode_wide().collect();
    if units.is_empty() || units.len() > MAX_NAME_UNITS {
        return Err(ProjectError::Invalid("local filename length is invalid"));
    }
    Ok(units)
}

fn open_native(
    parent: Option<&File>,
    name: &[u16],
    access: u32,
    share: u32,
    disposition: u32,
    options: u32,
) -> io::Result<File> {
    open_native_with_security(parent, name, access, share, disposition, options, null())
}

// The optional descriptor must remain valid for the duration of NtCreateFile.
fn open_native_with_security(
    parent: Option<&File>,
    name: &[u16],
    access: u32,
    share: u32,
    disposition: u32,
    options: u32,
    security_descriptor: *const SECURITY_DESCRIPTOR,
) -> io::Result<File> {
    let len = u16::try_from(size_of_val(name)).map_err(|_| io::ErrorKind::InvalidInput)?;
    let name = UNICODE_STRING {
        Length: len,
        MaximumLength: len,
        Buffer: name.as_ptr().cast_mut(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.map_or(null_mut(), AsRawHandle::as_raw_handle),
        ObjectName: &name,
        Attributes: OBJ_CASE_INSENSITIVE
            | if parent.is_some() {
                OBJ_DONT_REPARSE
            } else {
                0
            },
        SecurityDescriptor: security_descriptor,
        SecurityQualityOfService: null(),
    };
    let mut io_status = IO_STATUS_BLOCK::default();
    let mut handle: HANDLE = null_mut();
    // Root targets use a verified physical volume name. All subsequent names
    // are single checked components relative to a live pinned directory handle.
    let status = unsafe {
        NtCreateFile(
            &mut handle,
            access | SYNCHRONIZE,
            &attributes,
            &mut io_status,
            null(),
            FILE_ATTRIBUTE_NORMAL,
            share,
            disposition,
            options | FILE_SYNCHRONOUS_IO_NONALERT,
            null(),
            0,
        )
    };
    if status < 0 {
        return Err(nt_error(status));
    }
    if handle.is_null() {
        return Err(io::Error::other("local open returned no file handle"));
    }
    // The successful call transfers the single owned Windows handle.
    Ok(unsafe { File::from_raw_handle(handle) })
}

fn nt_error(status: i32) -> io::Error {
    // Converting a returned NTSTATUS does not dereference memory.
    io::Error::from_raw_os_error(unsafe { RtlNtStatusToDosError(status) } as i32)
}

fn read_names(
    buffer: &[u8],
    maximum: usize,
    output: &mut Vec<OsString>,
) -> Result<(), ProjectError> {
    let filename = offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
    let name_len = offset_of!(FILE_ID_BOTH_DIR_INFO, FileNameLength);
    let invalid = || ProjectError::Integrity("local directory enumeration returned invalid data");
    let mut entry = buffer;
    loop {
        if entry.len() < filename {
            return Err(invalid());
        }
        let step = u32::from_le_bytes(entry[..4].try_into().unwrap()) as usize;
        let length = u32::from_le_bytes(entry[name_len..name_len + 4].try_into().unwrap()) as usize;
        let boundary = if step == 0 { entry.len() } else { step };
        if length == 0
            || length & 1 != 0
            || boundary > entry.len()
            || boundary < filename
            || length > boundary - filename
        {
            return Err(invalid());
        }
        let utf16: Vec<u16> = entry[filename..filename + length]
            .chunks_exact(2)
            .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
            .collect();
        let name = OsString::from_wide(&utf16);
        if name != "." && name != ".." {
            if output.len() == maximum {
                return Err(ProjectError::Invalid(
                    "workspace directory contains too many entries",
                ));
            }
            output.push(name);
        }
        if step == 0 {
            return Ok(());
        }
        entry = &entry[step..];
    }
}

#[repr(C)]
struct RenameInfo {
    flags: u32,
    root: HANDLE,
    name_length: u32,
    name: [u16; MAX_NAME_UNITS],
}

fn rename_new(file: &File, directory: &File, name: &[u16]) -> Result<(), ProjectError> {
    rename_new_io(file, directory, name).map_err(|error| {
        if error.kind() == io::ErrorKind::AlreadyExists {
            ProjectError::Conflict("output already exists")
        } else {
            error.into()
        }
    })
}

fn rename_new_io(file: &File, directory: &File, name: &[u16]) -> io::Result<()> {
    let mut information = RenameInfo {
        flags: 0,
        root: directory.as_raw_handle(),
        name_length: size_of_val(name) as u32,
        name: [0; MAX_NAME_UNITS],
    };
    information.name[..name.len()].copy_from_slice(name);
    let length = offset_of!(RenameInfo, name) as u32 + information.name_length;
    let mut io_status = IO_STATUS_BLOCK::default();
    // A same-directory rename of the open stage handle. Zero flags refuse overwrite.
    let result = unsafe {
        NtSetInformationFile(
            file.as_raw_handle(),
            &mut io_status,
            (&information as *const RenameInfo).cast(),
            length,
            FileRenameInformation,
        )
    };
    if result >= 0 {
        return Ok(());
    }
    Err(nt_error(result))
}

fn discard_stage(file: &File) {
    let _ = mark_for_deletion(file);
}

fn mark_for_deletion(file: &File) -> io::Result<()> {
    let information = FILE_DISPOSITION_INFORMATION { DeleteFile: true };
    let mut io_status = IO_STATUS_BLOCK::default();
    // Set disposition on the retained file or directory handle.
    let result = unsafe {
        NtSetInformationFile(
            file.as_raw_handle(),
            &mut io_status,
            (&information as *const FILE_DISPOSITION_INFORMATION).cast(),
            size_of::<FILE_DISPOSITION_INFORMATION>() as u32,
            FileDispositionInformation,
        )
    };
    if result >= 0 {
        Ok(())
    } else {
        Err(nt_error(result))
    }
}
