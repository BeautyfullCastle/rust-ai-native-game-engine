//! Bounded child process in a kill-on-close Job Object, shared with the static starter bundle.
#![allow(clippy::disallowed_types)]
use std::{
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const MAX_COMMAND_OUTPUT_BYTES: usize = 1024 * 1024;

pub(crate) fn run_bounded(
    command: &mut Command,
    timeout: Duration,
    max_output: usize,
) -> Result<Vec<u8>, String> {
    if max_output > MAX_COMMAND_OUTPUT_BYTES {
        return Err("command output cap exceeds 1 MiB".into());
    }
    let deadline = Instant::now()
        .checked_add(timeout)
        .ok_or("command timeout is too large")?;
    let job = JobObject::new()?;
    use std::os::windows::process::CommandExt;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(0x0800_0000);
    let mut child = command.spawn().map_err(|error| error.to_string())?;
    if let Err(error) = job.assign(&child) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    let stdout = child.stdout.take().ok_or("child stdout was not captured")?;
    let stderr = child.stderr.take().ok_or("child stderr was not captured")?;
    let stdout_overflow = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stderr_overflow = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let capture_stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stdout_reader = capture_pipe(
        stdout,
        max_output,
        stdout_overflow.clone(),
        capture_stop.clone(),
    );
    let stderr_reader = capture_pipe(
        stderr,
        max_output,
        stderr_overflow.clone(),
        capture_stop.clone(),
    );
    let status = loop {
        if stdout_overflow.load(std::sync::atomic::Ordering::Relaxed)
            || stderr_overflow.load(std::sync::atomic::Ordering::Relaxed)
        {
            let _ = job.terminate(1);
            let _ = child.kill();
            let _ = child.wait();
            drop(job);
            capture_stop.store(true, std::sync::atomic::Ordering::Relaxed);
            let stdout = join_capture(stdout_reader)?;
            let stderr = join_capture(stderr_reader)?;
            return Err(format!(
                "command output exceeded {max_output} bytes; stdout: {}; stderr: {}",
                String::from_utf8_lossy(&stdout),
                String::from_utf8_lossy(&stderr)
            ));
        }
        if let Some(status) = child.try_wait().map_err(|error| error.to_string())? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = job.terminate(1);
            let _ = child.kill();
            let _ = child.wait();
            drop(job);
            capture_stop.store(true, std::sync::atomic::Ordering::Relaxed);
            let stdout = join_capture(stdout_reader)?;
            let stderr = join_capture(stderr_reader)?;
            return Err(format!(
                "command timed out after {timeout:?}; stdout: {}; stderr: {}",
                String::from_utf8_lossy(&stdout),
                String::from_utf8_lossy(&stderr)
            ));
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    drop(job);
    let drain_deadline = Instant::now() + Duration::from_millis(100);
    while (!stdout_reader.is_finished() || !stderr_reader.is_finished())
        && Instant::now() < drain_deadline
    {
        std::thread::sleep(Duration::from_millis(2));
    }
    capture_stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let stdout = join_capture(stdout_reader)?;
    let stderr = join_capture(stderr_reader)?;
    if stdout.len() > max_output || stderr.len() > max_output {
        return Err(format!("command output exceeded {max_output} bytes"));
    }
    if !status.success() {
        return Err(format!(
            "command exited with {status}; stdout: {}; stderr: {}",
            String::from_utf8_lossy(&stdout),
            String::from_utf8_lossy(&stderr)
        ));
    }
    Ok(stdout)
}

fn capture_pipe<R: std::io::Read + std::os::windows::io::AsRawHandle + Send + 'static>(
    mut reader: R,
    limit: usize,
    overflow: std::sync::Arc<std::sync::atomic::AtomicBool>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> std::thread::JoinHandle<Result<Vec<u8>, String>> {
    std::thread::spawn(move || {
        let capture_limit = limit.saturating_add(1);
        let mut output = Vec::with_capacity(capture_limit.min(8192));
        let mut buffer = [0_u8; 4096];
        loop {
            if stop.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
            let remaining = capture_limit.saturating_sub(output.len());
            if remaining == 0 {
                overflow.store(true, std::sync::atomic::Ordering::Relaxed);
                break;
            }
            let mut available = 0_u32;
            let peeked = unsafe {
                PeekNamedPipe(
                    reader.as_raw_handle().cast(),
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null_mut(),
                    &mut available,
                    std::ptr::null_mut(),
                )
            };
            if peeked == 0 {
                let error = std::io::Error::last_os_error();
                if matches!(error.raw_os_error(), Some(109 | 232)) {
                    break;
                }
                overflow.store(true, std::sync::atomic::Ordering::Relaxed);
                return Err(error.to_string());
            }
            if available == 0 {
                std::thread::sleep(Duration::from_millis(2));
                continue;
            }
            let read_limit = remaining.min(buffer.len()).min(available as usize);
            let read_count = match reader.read(&mut buffer[..read_limit]) {
                Ok(read_count) => read_count,
                Err(error) => {
                    overflow.store(true, std::sync::atomic::Ordering::Relaxed);
                    return Err(error.to_string());
                }
            };
            if read_count == 0 {
                break;
            }
            output.extend_from_slice(&buffer[..read_count]);
            if output.len() > limit {
                overflow.store(true, std::sync::atomic::Ordering::Relaxed);
                break;
            }
        }
        Ok(output)
    })
}

fn join_capture(
    reader: std::thread::JoinHandle<Result<Vec<u8>, String>>,
) -> Result<Vec<u8>, String> {
    reader
        .join()
        .map_err(|_| "command output reader panicked".to_string())?
}

struct JobObject(*mut std::ffi::c_void);

impl JobObject {
    fn new() -> Result<Self, String> {
        let handle = unsafe { CreateJobObjectW(std::ptr::null_mut(), std::ptr::null()) };
        if handle.is_null() {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let mut limits: ExtendedLimitInformation = unsafe { std::mem::zeroed() };
        limits.basic.limit_flags = 0x0000_2000;
        let success = unsafe {
            SetInformationJobObject(
                handle,
                9,
                (&mut limits as *mut ExtendedLimitInformation).cast(),
                std::mem::size_of::<ExtendedLimitInformation>() as u32,
            )
        };
        if success == 0 {
            let error = std::io::Error::last_os_error().to_string();
            unsafe { CloseHandle(handle) };
            return Err(error);
        }
        Ok(Self(handle))
    }

    fn assign(&self, child: &std::process::Child) -> Result<(), String> {
        use std::os::windows::io::AsRawHandle;
        let success = unsafe { AssignProcessToJobObject(self.0, child.as_raw_handle().cast()) };
        if success == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(())
    }

    fn terminate(&self, exit_code: u32) -> Result<(), String> {
        let success = unsafe { TerminateJobObject(self.0, exit_code) };
        if success == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(())
    }
}

impl Drop for JobObject {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

#[repr(C)]
struct BasicLimitInformation {
    per_process_user_time_limit: i64,
    per_job_user_time_limit: i64,
    limit_flags: u32,
    minimum_working_set_size: usize,
    maximum_working_set_size: usize,
    active_process_limit: u32,
    affinity: usize,
    priority_class: u32,
    scheduling_class: u32,
}

#[repr(C)]
struct IoCounters {
    read_operation_count: u64,
    write_operation_count: u64,
    other_operation_count: u64,
    read_transfer_count: u64,
    write_transfer_count: u64,
    other_transfer_count: u64,
}

#[repr(C)]
struct ExtendedLimitInformation {
    basic: BasicLimitInformation,
    io: IoCounters,
    process_memory_limit: usize,
    job_memory_limit: usize,
    peak_process_memory_used: usize,
    peak_job_memory_used: usize,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateJobObjectW(
        attributes: *mut std::ffi::c_void,
        name: *const u16,
    ) -> *mut std::ffi::c_void;
    fn PeekNamedPipe(
        pipe: *mut std::ffi::c_void,
        buffer: *mut std::ffi::c_void,
        buffer_size: u32,
        bytes_read: *mut u32,
        total_available: *mut u32,
        bytes_left_this_message: *mut u32,
    ) -> i32;
    fn SetInformationJobObject(
        job: *mut std::ffi::c_void,
        class: i32,
        information: *mut std::ffi::c_void,
        information_length: u32,
    ) -> i32;
    fn AssignProcessToJobObject(job: *mut std::ffi::c_void, process: *mut std::ffi::c_void) -> i32;
    fn TerminateJobObject(job: *mut std::ffi::c_void, exit_code: u32) -> i32;
    fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
}
