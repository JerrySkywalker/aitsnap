// SPDX-License-Identifier: Apache-2.0

//! Private staged protocol for the packaged interactive-user COM STA subprocess.

#[cfg(test)]
use super::word_stage::PrivateStage;
use super::word_stage::STAGE_PREFIX;
use aitsnap_project_core::word::{ReportLayout, ReportScratch, report_digest};
use serde::{Deserialize, Serialize};
use std::{
    env,
    ffi::c_void,
    fs::File,
    io::{self, Read, Write},
    os::windows::{ffi::OsStrExt, io::AsRawHandle, process::CommandExt},
    path::Path,
    process::{Child, Command, Stdio},
    ptr::null,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, ERROR_TIMEOUT, GetLastError, HANDLE, SetLastError,
    },
    System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob,
            JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectExtendedLimitInformation, OpenJobObjectW, SetInformationJobObject,
            TerminateJobObject,
        },
        Threading::{CREATE_NO_WINDOW, GetCurrentProcess},
    },
};

pub const DOCUMENT_BYTES: u64 = 64 * 1024 * 1024;
// JOB_OBJECT_QUERY access mask from winnt.h.
const JOB_OBJECT_QUERY: u32 = 0x0004;
const REQUEST_BYTES: u64 = 64 * 1024;
const RESPONSE_BYTES: u64 = 4096;
const PNG_BYTES: u64 = 72 * 1024 * 1024;
pub(super) const ITEM_LIMIT: usize = 16;

const WORKER_FLAG: &str = "--word-report-worker";
const GATE: u8 = b'W';
pub const PROTOCOL_VERSION: u8 = 2;
pub const INPUT_DOCUMENT: &str = "input.docx";
pub const OUTPUT_DOCUMENT: &str = "output.docx";
pub const BOOTSTRAP_DOCUMENT: &str = "bootstrap.docx";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Check,
    Publish,
    Inspect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Complete,
    Unavailable,
    Busy,
    Unsupported,
    Unverified,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageProof {
    pub sha256: String,
    pub caption: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub version: u8,
    pub nonce: String,
    pub job_id: String,
    pub operation: Operation,
    pub marker: String,
    pub fingerprint: String,
    pub document_sha256: String,
    pub layout: ReportLayout,
    pub heading: String,
    pub images: Vec<ImageProof>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    version: u8,
    nonce: String,
    job_id: String,
    operation: Operation,
    marker: String,
    fingerprint: String,
    input_sha256: String,
    pub outcome: Outcome,
    pub document_sha256: Option<String>,
}

unsafe extern "C" {
    fn aitsnap_word_document(
        operation: i32,
        input: *const u16,
        output: *const u16,
        bootstrap: *const u16,
        owner_job: *const u16,
        nonce: *const u16,
        marker: *const u16,
        fingerprint: *const u16,
        heading: *const u16,
        images: *const *const u16,
        captions: *const *const u16,
        count: i32,
        table: i32,
        materialize_output: extern "C" fn(*mut c_void, *const u16, u32) -> i32,
        verify_context: *mut c_void,
    ) -> i32;
}

pub fn stage_name(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let identity = name.strip_prefix(STAGE_PREFIX)?;
    (identity.len() == 32 && lower_hex(identity)).then(|| name.to_owned())
}

#[cfg(test)]
fn new_stage(parent: &Path) -> io::Result<PrivateStage> {
    PrivateStage::create(&ReportScratch::open(parent).map_err(io::Error::other)?)
}

pub fn image_name(index: usize) -> String {
    format!("image-{index:02}.png")
}

fn is_digest(value: &str) -> bool {
    value.len() == 64 && lower_hex(value)
}

fn lower_hex(value: &str) -> bool {
    value
        .bytes()
        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn is_text(value: &str) -> bool {
    value.len() <= aitsnap_project_core::MAX_CONTEXT_BYTES && !value.chars().any(char::is_control)
}

impl Request {
    fn valid(&self, directory: &Path) -> bool {
        self.version == PROTOCOL_VERSION
            && stage_name(directory).as_deref() == Some(self.nonce.as_str())
            && is_digest(&self.job_id)
            && self.marker == format!("AITSnap_{}", &self.job_id[..32])
            && is_digest(&self.fingerprint)
            && is_digest(&self.document_sha256)
            && is_text(&self.heading)
            && self.images.len() <= ITEM_LIMIT
            && (self.operation == Operation::Publish) != self.images.is_empty()
            && self
                .images
                .iter()
                .all(|item| is_digest(&item.sha256) && is_text(&item.caption))
    }
}

impl Receipt {
    fn valid(&self, request: &Request) -> bool {
        self.version == PROTOCOL_VERSION
            && self.version == request.version
            && self.nonce == request.nonce
            && self.job_id == request.job_id
            && self.operation == request.operation
            && self.marker == request.marker
            && self.fingerprint == request.fingerprint
            && self.input_sha256 == request.document_sha256
            && (self.outcome == Outcome::Complete) == self.document_sha256.is_some()
            && self.document_sha256.as_deref().is_none_or(is_digest)
    }
}

pub fn is_worker() -> bool {
    let mut args = env::args_os().skip(1);
    args.next().is_some_and(|first| first == WORKER_FLAG) && args.next().is_none()
}

pub fn worker_main() -> i32 {
    if worker_inner().is_ok() { 0 } else { 2 }
}

fn worker_inner() -> Result<(), ()> {
    let mut gate = [0u8; 1];
    let mut pipe = io::stdin().lock();
    pipe.read_exact(&mut gate).map_err(|_| ())?;
    let mut trailing = [0u8; 1];
    if gate[0] != GATE || pipe.read(&mut trailing).map_err(|_| ())? != 0 {
        return Err(());
    }
    let path = env::current_dir().map_err(|_| ())?;
    let stage = ReportScratch::open(&path).map_err(|_| ())?;
    let request_file = stage.pin_read_only("request.json").map_err(|_| ())?;
    let descriptor = ReportScratch::read_pinned(&request_file, REQUEST_BYTES).map_err(|_| ())?;
    let request: Request = serde_json::from_slice(&descriptor).map_err(|_| ())?;
    if !request.valid(stage.path()) || !current_process_has_job(&request.nonce) {
        return Err(());
    }
    let (outcome, document_sha256) = execute(&stage, &request);
    let result = Receipt {
        version: request.version,
        nonce: request.nonce,
        job_id: request.job_id,
        operation: request.operation,
        marker: request.marker,
        fingerprint: request.fingerprint,
        input_sha256: request.document_sha256,
        outcome,
        document_sha256,
    };
    let bytes = serde_json::to_vec(&result).map_err(|_| ())?;
    stage.publish("response.json", &bytes).map_err(|_| ())?;
    Ok(())
}

fn execute(stage: &ReportScratch, request: &Request) -> (Outcome, Option<String>) {
    let Ok(input) = stage.pin_read_only(INPUT_DOCUMENT) else {
        return (Outcome::Unsupported, None);
    };
    let Ok(document) = ReportScratch::read_pinned(&input, DOCUMENT_BYTES) else {
        return (Outcome::Unsupported, None);
    };
    if report_digest(&document) != request.document_sha256
        || super::word_docx::restricted_docx(&document).is_err()
    {
        return (Outcome::Unsupported, None);
    }
    let mut media: Vec<File> = Vec::with_capacity(request.images.len());
    let mut names = Vec::with_capacity(request.images.len());
    let mut captions = Vec::with_capacity(request.images.len());
    for (index, proof) in request.images.iter().enumerate() {
        let name = image_name(index);
        let Ok(pinned) = stage.pin_read_only(&name) else {
            return (Outcome::Unsupported, None);
        };
        let Ok(bytes) = ReportScratch::read_pinned(&pinned, PNG_BYTES) else {
            return (Outcome::Unsupported, None);
        };
        if !valid_png(&bytes) || report_digest(&bytes) != proof.sha256 {
            return (Outcome::Unsupported, None);
        }
        media.push(pinned);
        names.push(wide_path(&stage.path().join(&name)));
        captions.push(wide_text(&proof.caption));
    }

    let Ok(seed) = super::word_docx::blank_docx() else {
        return (Outcome::Unsupported, None);
    };
    let Ok(bootstrap_file) = stage.publish(BOOTSTRAP_DOCUMENT, &seed) else {
        return (Outcome::Unsupported, None);
    };
    let Ok(bootstrap_handle) = stage.pin_read_only(BOOTSTRAP_DOCUMENT) else {
        return (Outcome::Unsupported, None);
    };
    if !ReportScratch::read_pinned(&bootstrap_handle, DOCUMENT_BYTES)
        .is_ok_and(|bytes| bytes == seed)
    {
        return (Outcome::Unsupported, None);
    }
    let input_path = wide_path(&stage.path().join(INPUT_DOCUMENT));
    let output_path = wide_path(&stage.path().join(OUTPUT_DOCUMENT));
    let bootstrap_path = wide_path(&bootstrap_file);
    let owner_job = job_name(&request.nonce);
    let nonce = wide_text(&request.nonce);
    let marker = wide_text(&request.marker);
    let fingerprint = wide_text(&request.fingerprint);
    let heading = wide_text(&request.heading);
    let image_pointers: Vec<_> = names.iter().map(|value| value.as_ptr()).collect();
    let caption_pointers: Vec<_> = captions.iter().map(|value| value.as_ptr()).collect();
    let operation = match request.operation {
        Operation::Check => 0,
        Operation::Publish => 1,
        Operation::Inspect => 2,
    };
    // All inputs are terminated UTF-16, including every pointer in the
    // matched count-bounded arrays. The buffers and pinned media outlive COM.
    let mut proof = OutputVerification {
        stage,
        original: &document,
        output: None,
    };
    let status = unsafe {
        aitsnap_word_document(
            operation,
            input_path.as_ptr(),
            output_path.as_ptr(),
            bootstrap_path.as_ptr(),
            owner_job.as_ptr(),
            nonce.as_ptr(),
            marker.as_ptr(),
            fingerprint.as_ptr(),
            heading.as_ptr(),
            image_pointers.as_ptr(),
            caption_pointers.as_ptr(),
            image_pointers.len() as i32,
            i32::from(request.layout == ReportLayout::Table),
            materialize_word_output,
            (&mut proof as *mut OutputVerification<'_>).cast(),
        )
    };
    if status != 0 {
        return (
            match status {
                2 => Outcome::Unavailable,
                3 => Outcome::Busy,
                4 => Outcome::Unsupported,
                _ => Outcome::Unverified,
            },
            None,
        );
    }
    if request.operation != Operation::Publish {
        return (Outcome::Complete, Some(request.document_sha256.clone()));
    }
    if let Some(digest) = proof.confirm_readback()
        && digest != request.document_sha256
    {
        return (Outcome::Complete, Some(digest));
    }
    (Outcome::Unverified, None)
}

struct OutputVerification<'a> {
    stage: &'a ReportScratch,
    original: &'a [u8],
    output: Option<BoundOutput>,
}

struct BoundOutput {
    file: File,
    identity: [u64; 3],
    digest: String,
}

impl OutputVerification<'_> {
    fn save_model(&mut self, flat: &str) -> Result<(), ()> {
        if self.output.is_some() {
            return Err(());
        }
        let bytes =
            super::word_flat_opc::materialize(flat, self.original, DOCUMENT_BYTES as usize)?;
        // Derive the authoritative digest before any output path is opened.
        let expected = report_digest(&bytes);
        self.stage
            .publish(OUTPUT_DOCUMENT, &bytes)
            .map_err(|_| ())?;
        self.bind_materialized(&expected)
    }

    fn bind_materialized(&mut self, expected: &str) -> Result<(), ()> {
        let file = self.stage.pin_read_only(OUTPUT_DOCUMENT).map_err(|_| ())?;
        let identity = ReportScratch::file_identity(&file).map_err(|_| ())?;
        let bytes = ReportScratch::read_pinned(&file, DOCUMENT_BYTES).map_err(|_| ())?;
        if report_digest(&bytes) != expected {
            return Err(());
        }
        self.output = Some(BoundOutput {
            file,
            identity,
            digest: expected.to_owned(),
        });
        Ok(())
    }

    fn confirm_readback(&self) -> Option<String> {
        let bound = self.output.as_ref()?;
        let named = self.stage.pin_read_only(OUTPUT_DOCUMENT).ok()?;
        let identity = ReportScratch::file_identity(&named).ok()?;
        let bytes = ReportScratch::read_pinned(&bound.file, DOCUMENT_BYTES).ok()?;
        (identity == bound.identity && report_digest(&bytes) == bound.digest)
            .then(|| bound.digest.clone())
    }
}

extern "C" fn materialize_word_output(context: *mut c_void, flat: *const u16, units: u32) -> i32 {
    let length = units as usize;
    if flat.is_null() || !(1..=super::word_flat_opc::MAX_FLAT_UNITS).contains(&length) {
        return 0;
    }
    // The COM STA owns the full BSTR for the duration of this synchronous call.
    let Some(verification) = (unsafe { context.cast::<OutputVerification<'_>>().as_mut() }) else {
        return 0;
    };
    let model = unsafe { std::slice::from_raw_parts(flat, length) };
    let Ok(xml) = String::from_utf16(model) else {
        return 0;
    };
    i32::from(verification.save_model(&xml).is_ok())
}

fn valid_png(bytes: &[u8]) -> bool {
    if bytes.get(..16) != Some(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR") {
        return false;
    }
    let Some(dimensions) = bytes.get(16..24) else {
        return false;
    };
    let width = u32::from_be_bytes(dimensions[..4].try_into().unwrap());
    let height = u32::from_be_bytes(dimensions[4..].try_into().unwrap());
    (1..=aitsnap_project_core::MAX_EDGE).contains(&width)
        && (1..=aitsnap_project_core::MAX_EDGE).contains(&height)
        && u64::from(width) * u64::from(height) <= aitsnap_project_core::MAX_PIXELS
}

fn wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn wide_text(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

pub fn dispatch(
    stage: &ReportScratch,
    request: &Request,
    timeout: Duration,
) -> Result<Receipt, ()> {
    if !request.valid(stage.path()) {
        return Err(());
    }
    let descriptor = serde_json::to_vec(request).map_err(|_| ())?;
    if descriptor.len() as u64 > REQUEST_BYTES {
        return Err(());
    }
    stage.publish("request.json", &descriptor).map_err(|_| ())?;
    let manifest = stage.pin_read_only("request.json").map_err(|_| ())?;
    if ReportScratch::read_pinned(&manifest, REQUEST_BYTES).map_err(|_| ())? != descriptor {
        return Err(());
    }
    let image = env::current_exe().map_err(|_| ())?;
    let mut child = Command::new(image)
        .arg(WORKER_FLAG)
        .current_dir(stage.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|_| ())?;
    supervise(&mut child, timeout, Some(&request.nonce))?;
    let bytes = stage
        .read("response.json", RESPONSE_BYTES)
        .map_err(|_| ())?;
    let result: Receipt = serde_json::from_slice(&bytes).map_err(|_| ())?;
    if !result.valid(request) {
        return Err(());
    }
    Ok(result)
}

fn job_name(nonce: &str) -> Vec<u16> {
    wide_text(&format!("Local\\AITSnap.Word.Report.{nonce}"))
}

fn current_process_has_job(nonce: &str) -> bool {
    let name = job_name(nonce);
    // Borrow query access only for the synchronous membership verification.
    // The host remains the sole holder of the Job handle during Office work.
    let handle = unsafe { OpenJobObjectW(JOB_OBJECT_QUERY, 0, name.as_ptr()) };
    if handle.is_null() {
        return false;
    }
    let job = ProcessJob(handle);
    let mut member = 0;
    (unsafe { IsProcessInJob(GetCurrentProcess(), job.0, &mut member) }) != 0 && member != 0
}

struct ProcessJob(HANDLE);

impl ProcessJob {
    fn assign(child: &Child, nonce: Option<&str>) -> io::Result<Self> {
        // The helper waits for one byte. No COM operation can run before this succeeds.
        let name = nonce.map(job_name);
        let handle = unsafe {
            SetLastError(0);
            CreateJobObjectW(null(), name.as_ref().map_or(null(), |value| value.as_ptr()))
        };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = Self(handle);
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Word worker Job identity already exists",
            ));
        }
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
            | JOB_OBJECT_LIMIT_PROCESS_MEMORY;
        limits.BasicLimitInformation.ActiveProcessLimit = 2;
        limits.ProcessMemoryLimit = 512 * 1024 * 1024;
        // Methods take the still-owned job and child handles and a C-layout limits record.
        if unsafe {
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        } == 0
            || unsafe { AssignProcessToJobObject(job.0, child.as_raw_handle()) } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }
}

impl Drop for ProcessJob {
    fn drop(&mut self) {
        // KILL_ON_JOB_CLOSE is scoped to this private Job containing only the helper and its owned Word child.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

fn supervise(child: &mut Child, timeout: Duration, nonce: Option<&str>) -> Result<(), ()> {
    let job = match ProcessJob::assign(child, nonce) {
        Ok(value) => value,
        Err(_) => {
            child.stdin.take();
            let _ = child.kill();
            reap(child);
            return Err(());
        }
    };
    let sent = child
        .stdin
        .take()
        .is_some_and(|mut pipe| pipe.write_all(&[GATE]).is_ok());
    let deadline = Instant::now() + timeout;
    if sent {
        while Instant::now() < deadline {
            match child.try_wait() {
                Ok(Some(status)) => return if status.success() { Ok(()) } else { Err(()) },
                Ok(None) => thread::sleep(Duration::from_millis(25)),
                Err(_) => break,
            }
        }
    }
    // KILL_ON_JOB_CLOSE also applies on unwinding. Give a timed-out worker
    // an explicit unsuccessful status before checking its process exit here.
    if unsafe { TerminateJobObject(job.0, ERROR_TIMEOUT) } == 0 {
        let _ = child.kill();
    }
    drop(job);
    reap(child);
    Err(())
}

fn reap(child: &mut Child) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if !matches!(child.try_wait(), Ok(None)) {
            return;
        }
        thread::sleep(Duration::from_millis(25));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(nonce: String) -> Request {
        let job_id = "a".repeat(64);
        Request {
            version: PROTOCOL_VERSION,
            nonce,
            job_id,
            operation: Operation::Check,
            marker: format!("AITSnap_{}", "a".repeat(32)),
            fingerprint: "c".repeat(64),
            document_sha256: "d".repeat(64),
            layout: ReportLayout::Inline,
            heading: String::new(),
            images: vec![],
        }
    }

    #[test]
    fn validates_fixed_worker_identity_and_bounds() {
        let root = Path::new("C:\\fixture\\aitsnap-word-0123456789abcdef0123456789abcdef");
        let mut request = fixture("aitsnap-word-0123456789abcdef0123456789abcdef".into());
        assert!(request.valid(root));
        request.nonce = "aitsnap-word-ffffffffffffffffffffffffffffffff".into();
        assert!(!request.valid(root));
        request.nonce = "aitsnap-word-0123456789abcdef0123456789abcdef".into();
        request.operation = Operation::Publish;
        assert!(!request.valid(root));
        request.images.push(ImageProof {
            sha256: "d".repeat(64),
            caption: "safe".into(),
        });
        assert!(request.valid(root));
        request.images[0].caption = "invalid\0caption".into();
        assert!(!request.valid(root));
    }

    #[test]
    fn rejects_cross_job_reply_and_unverified_success() {
        let request = fixture("aitsnap-word-0123456789abcdef0123456789abcdef".into());
        let mut response = Receipt {
            version: PROTOCOL_VERSION,
            nonce: request.nonce.clone(),
            job_id: request.job_id.clone(),
            operation: request.operation,
            marker: request.marker.clone(),
            fingerprint: request.fingerprint.clone(),
            input_sha256: request.document_sha256.clone(),
            outcome: Outcome::Complete,
            document_sha256: Some("e".repeat(64)),
        };
        assert!(response.valid(&request));
        response.job_id = "f".repeat(64);
        assert!(!response.valid(&request));
        response.job_id = request.job_id.clone();
        response.input_sha256 = "f".repeat(64);
        assert!(!response.valid(&request));
        response.input_sha256 = request.document_sha256.clone();
        response.document_sha256 = None;
        assert!(!response.valid(&request));
    }

    #[test]
    fn synthetic_stage_rejects_changed_document_before_entering_com() {
        let root = tempfile::tempdir().unwrap();
        let stage = new_stage(root.path()).unwrap();
        let handles = ReportScratch::open(stage.path()).unwrap();
        handles
            .publish(INPUT_DOCUMENT, b"synthetic input, not a DOCX")
            .unwrap();
        let request = fixture(stage_name(handles.path()).unwrap());
        assert_eq!(execute(&handles, &request), (Outcome::Unsupported, None));
    }

    #[test]
    fn verified_docx_paths_remain_pinned_through_readback() {
        let root = tempfile::tempdir().unwrap();
        let stage = new_stage(root.path()).unwrap();
        let staged = ReportScratch::open(stage.path()).unwrap();
        let bytes = super::super::word_docx::blank_docx().unwrap();
        let input = staged.publish(INPUT_DOCUMENT, &bytes).unwrap();
        let output = staged.publish(OUTPUT_DOCUMENT, &bytes).unwrap();
        let held = staged.pin_read_only(INPUT_DOCUMENT).unwrap();
        assert!(std::fs::rename(&input, stage.path().join("substitute-input.docx")).is_err());
        assert!(std::fs::write(&input, b"synthetic other input").is_err());
        assert_eq!(
            ReportScratch::read_pinned(&held, DOCUMENT_BYTES).unwrap(),
            bytes
        );
        let mut proof = OutputVerification {
            stage: &staged,
            original: &bytes,
            output: None,
        };
        let expected = report_digest(&bytes);
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        };
        let incompatible = std::fs::OpenOptions::new()
            .write(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .open(&output)
            .unwrap();
        assert!(proof.bind_materialized(&expected).is_err());
        assert!(proof.confirm_readback().is_none());
        drop(incompatible);
        assert!(
            proof
                .bind_materialized(&report_digest(b"different content"))
                .is_err()
        );
        assert!(proof.confirm_readback().is_none());
        proof.bind_materialized(&expected).unwrap();
        assert!(std::fs::rename(&output, stage.path().join("substitute-output.docx")).is_err());
        assert_eq!(proof.confirm_readback().unwrap(), report_digest(&bytes));
    }

    #[test]
    fn different_well_formed_package_at_first_pin_cannot_replace_live_model() {
        use super::super::{word_docx, word_flat_opc};
        let root = tempfile::tempdir().unwrap();
        let stage = new_stage(root.path()).unwrap();
        let scratch = ReportScratch::open(stage.path()).unwrap();
        let original = word_docx::blank_docx().unwrap();
        let expected = word_flat_opc::materialize(
            &word_flat_opc::flat_fixture("fixture marker with original text", true),
            &original,
            DOCUMENT_BYTES as usize,
        )
        .unwrap();
        let alternate = word_flat_opc::materialize(
            &word_flat_opc::flat_fixture("fixture marker with substituted text", true),
            &original,
            DOCUMENT_BYTES as usize,
        )
        .unwrap();
        let mut proof = OutputVerification {
            stage: &scratch,
            original: &original,
            output: None,
        };
        scratch.publish(OUTPUT_DOCUMENT, &alternate).unwrap();
        assert!(proof.bind_materialized(&report_digest(&expected)).is_err());
        assert!(proof.confirm_readback().is_none());
        let flat = word_flat_opc::flat_fixture("fixture marker with original text", true);
        assert!(proof.save_model(&flat).is_err());
        assert_eq!(
            scratch.read(OUTPUT_DOCUMENT, DOCUMENT_BYTES).unwrap(),
            alternate
        );
    }

    #[test]
    #[ignore = "started as an owned subprocess against an intentionally invalid DOCX"]
    fn synthetic_worker_main() {
        assert_eq!(worker_main(), 0);
    }

    #[test]
    fn synthetic_subprocess_validates_stage_and_returns_a_correlated_receipt() {
        let root = tempfile::tempdir().unwrap();
        let stage = new_stage(root.path()).unwrap();
        let handles = ReportScratch::open(stage.path()).unwrap();
        let invalid_document = b"intentionally invalid synthetic DOCX";
        handles.publish(INPUT_DOCUMENT, invalid_document).unwrap();
        let mut request = fixture(stage_name(handles.path()).unwrap());
        request.document_sha256 = report_digest(invalid_document);
        handles
            .publish("request.json", &serde_json::to_vec(&request).unwrap())
            .unwrap();
        let mut child = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "word_worker::tests::synthetic_worker_main",
                "--ignored",
            ])
            .current_dir(handles.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        assert_eq!(
            supervise(&mut child, Duration::from_secs(5), Some(&request.nonce)),
            Ok(())
        );
        let bytes = handles.read("response.json", RESPONSE_BYTES).unwrap();
        let receipt: Receipt = serde_json::from_slice(&bytes).unwrap();
        assert!(receipt.valid(&request));
        assert_eq!(receipt.outcome, Outcome::Unsupported);
    }

    #[test]
    #[ignore = "started as an owned synthetic subprocess by the supervisor test"]
    fn synthetic_child() {
        use std::io::Read;
        let mut gate = [0; 1];
        io::stdin().read_exact(&mut gate).unwrap();
        assert_eq!(gate, [GATE]);
        if env::var_os("AITSNAP_TEST_WORD_SLOW").is_some() {
            thread::sleep(Duration::from_secs(30));
        }
    }

    #[test]
    #[ignore = "owned in-Job descendant, no Office present"]
    fn synthetic_word_descendant() {
        thread::sleep(Duration::from_secs(30));
    }

    #[test]
    #[ignore = "owns a synthetic descendant for the host Job-lifetime test"]
    fn synthetic_descendant_parent() {
        let mut gate = [0; 1];
        io::stdin().read_exact(&mut gate).unwrap();
        assert_eq!(gate, [GATE]);
        let nonce = env::var("AITSNAP_TEST_WORD_JOB_NONCE").unwrap();
        assert!(current_process_has_job(&nonce));
        let mut child = synthetic_process("synthetic_word_descendant")
            .spawn()
            .unwrap();
        std::fs::write(
            env::var_os("AITSNAP_TEST_WORD_DESCENDANT_PID").unwrap(),
            child.id().to_string(),
        )
        .unwrap();
        let _ = child.wait();
    }

    fn synthetic_process(name: &str) -> Command {
        let mut command = Command::new(env::current_exe().unwrap());
        command
            .args([
                "--exact",
                &format!("word_worker::tests::{name}"),
                "--ignored",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW);
        command
    }

    #[test]
    fn dropping_only_the_worker_job_reaps_its_owned_descendant() {
        use windows_sys::Win32::{
            Foundation::WAIT_OBJECT_0,
            System::Threading::{
                OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
                WaitForSingleObject,
            },
        };
        let root = tempfile::tempdir().unwrap();
        let stage = new_stage(root.path()).unwrap();
        let nonce = stage_name(stage.path()).unwrap();
        let probe = stage.path().join("synthetic-descendant.pid");
        let mut helper = synthetic_process("synthetic_descendant_parent")
            .env("AITSNAP_TEST_WORD_JOB_NONCE", &nonce)
            .env("AITSNAP_TEST_WORD_DESCENDANT_PID", &probe)
            .spawn()
            .unwrap();
        let job = ProcessJob::assign(&helper, Some(&nonce)).unwrap();
        helper.stdin.take().unwrap().write_all(&[GATE]).unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        let pid = loop {
            if let Ok(value) = std::fs::read_to_string(&probe)
                && let Ok(pid) = value.parse::<u32>()
            {
                break pid;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(25));
        };
        let descendant = unsafe {
            OpenProcess(
                PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                pid,
            )
        };
        assert!(!descendant.is_null());
        let mut member = 0;
        assert_ne!(unsafe { IsProcessInJob(descendant, job.0, &mut member) }, 0);
        assert_ne!(member, 0);
        drop(job);
        assert_eq!(
            unsafe { WaitForSingleObject(descendant, 3000) },
            WAIT_OBJECT_0
        );
        unsafe {
            CloseHandle(descendant);
        }
        reap(&mut helper);
        assert!(helper.try_wait().unwrap().is_some());
        ReportScratch::open(stage.path())
            .unwrap()
            .discard_generated("synthetic-descendant.pid")
            .unwrap();
    }

    #[test]
    fn bounds_and_reaps_only_its_synthetic_child() {
        let command = |slow: bool| {
            let mut command = Command::new(env::current_exe().unwrap());
            command
                .args([
                    "--exact",
                    "word_worker::tests::synthetic_child",
                    "--ignored",
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW);
            if slow {
                command.env("AITSNAP_TEST_WORD_SLOW", "1");
            }
            command.spawn().unwrap()
        };
        let mut quick = command(false);
        assert_eq!(supervise(&mut quick, Duration::from_secs(5), None), Ok(()));
        assert!(quick.try_wait().unwrap().unwrap().success());
        let mut slow = command(true);
        assert_eq!(
            supervise(&mut slow, Duration::from_millis(150), None),
            Err(())
        );
        assert!(
            slow.try_wait()
                .unwrap()
                .is_some_and(|status| !status.success())
        );
    }
}
