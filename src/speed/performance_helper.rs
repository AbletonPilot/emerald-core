//! Closed protocol for the commercial-v1 privileged Performance helper.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rand::RngCore;

pub const PERFORMANCE_HELPER_PROTOCOL_VERSION: u16 = 3;
pub const REQUEST_NONCE_BYTES: usize = 32;
pub const MAX_HELPER_TIMEOUT_MS: u64 = 15_000;
pub const MAX_REQUEST_AGE_MS: u64 = 30_000;
pub const MAX_FUTURE_SKEW_MS: u64 = 5_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum HelperOperation {
    FlushDnsCache = 1,
    FreeUpMemory = 2,
}

impl HelperOperation {
    pub const ALL: [Self; 2] = [Self::FlushDnsCache, Self::FreeUpMemory];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtocolError {
    UnsupportedVersion,
    InvalidTimeout,
    InvalidExpiry,
    StaleRequest,
    FutureRequest,
    ExpiredRequest,
    CorrelationMismatch,
    InvalidStepShape,
    InvalidTerminalShape,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperRequest {
    pub version: u16,
    pub request_nonce: [u8; REQUEST_NONCE_BYTES],
    pub operation: HelperOperation,
    pub timeout_ms: u64,
    pub issued_at_unix_ms: u64,
    pub expires_at_unix_ms: u64,
}

impl HelperRequest {
    pub fn new(operation: HelperOperation, timeout: Duration) -> Result<Self, ProtocolError> {
        let mut request_nonce = [0; REQUEST_NONCE_BYTES];
        rand::rng().fill_bytes(&mut request_nonce);
        let timeout_ms = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX);
        let issued_at_unix_ms = unix_time_ms();
        let request = Self {
            version: PERFORMANCE_HELPER_PROTOCOL_VERSION,
            request_nonce,
            operation,
            timeout_ms,
            issued_at_unix_ms,
            expires_at_unix_ms: issued_at_unix_ms.saturating_add(timeout_ms),
        };
        request.validate()?;
        Ok(request)
    }

    pub fn validate(&self) -> Result<(), ProtocolError> {
        self.validate_execute_at(unix_time_ms())
    }

    fn validate_envelope_at(&self, now_unix_ms: u64) -> Result<(), ProtocolError> {
        if self.version != PERFORMANCE_HELPER_PROTOCOL_VERSION {
            return Err(ProtocolError::UnsupportedVersion);
        }
        if self.timeout_ms == 0 || self.timeout_ms > MAX_HELPER_TIMEOUT_MS {
            return Err(ProtocolError::InvalidTimeout);
        }
        if self.expires_at_unix_ms != self.issued_at_unix_ms.saturating_add(self.timeout_ms) {
            return Err(ProtocolError::InvalidExpiry);
        }
        if self.issued_at_unix_ms > now_unix_ms.saturating_add(MAX_FUTURE_SKEW_MS) {
            return Err(ProtocolError::FutureRequest);
        }
        if now_unix_ms.saturating_sub(self.issued_at_unix_ms) > MAX_REQUEST_AGE_MS {
            return Err(ProtocolError::StaleRequest);
        }
        Ok(())
    }

    pub fn validate_execute_at(&self, now_unix_ms: u64) -> Result<(), ProtocolError> {
        self.validate_envelope_at(now_unix_ms)?;
        if now_unix_ms >= self.expires_at_unix_ms {
            return Err(ProtocolError::ExpiredRequest);
        }
        Ok(())
    }

    pub fn validate_cancel_at(&self, now_unix_ms: u64) -> Result<(), ProtocolError> {
        self.validate_envelope_at(now_unix_ms)
    }

    fn remaining_budget_at(&self, now_unix_ms: u64) -> Result<Duration, ProtocolError> {
        self.validate_execute_at(now_unix_ms)?;
        Ok(Duration::from_millis(
            self.expires_at_unix_ms.saturating_sub(now_unix_ms),
        ))
    }
}

fn unix_time_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum HelperStep {
    DnsCacheFlush = 1,
    MdnsResponderReload = 2,
    MemoryReclaim = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum StepTerminal {
    NotStarted = 0,
    Completed = 1,
    Cancelled = 2,
    TimedOut = 3,
    PermissionDenied = 4,
    Failed = 5,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepAcknowledgement {
    pub step: HelperStep,
    pub terminal: StepTerminal,
}

impl StepAcknowledgement {
    pub const fn new(step: HelperStep, terminal: StepTerminal) -> Self {
        Self { step, terminal }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum HelperTerminal {
    Completed = 1,
    Partial = 2,
    PreStartCancelled = 3,
    Cancelled = 4,
    TimedOut = 5,
    PermissionDenied = 6,
    Failed = 7,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperResponse {
    pub version: u16,
    pub request_nonce: [u8; REQUEST_NONCE_BYTES],
    pub operation: HelperOperation,
    pub terminal: HelperTerminal,
    pub steps: Vec<StepAcknowledgement>,
}

impl HelperResponse {
    pub fn completed_for(request: &HelperRequest, steps: Vec<StepAcknowledgement>) -> Self {
        Self {
            version: request.version,
            request_nonce: request.request_nonce,
            operation: request.operation,
            terminal: HelperTerminal::Completed,
            steps,
        }
    }
}

pub fn validate_response(
    request: &HelperRequest,
    response: &HelperResponse,
) -> Result<(), ProtocolError> {
    if response.version != request.version
        || response.request_nonce != request.request_nonce
        || response.operation != request.operation
    {
        return Err(ProtocolError::CorrelationMismatch);
    }
    let expected: &[HelperStep] = match request.operation {
        HelperOperation::FlushDnsCache => {
            &[HelperStep::DnsCacheFlush, HelperStep::MdnsResponderReload]
        }
        HelperOperation::FreeUpMemory => &[HelperStep::MemoryReclaim],
    };
    if response.steps.len() != expected.len()
        || response
            .steps
            .iter()
            .map(|ack| ack.step)
            .ne(expected.iter().copied())
    {
        return Err(ProtocolError::InvalidStepShape);
    }
    if terminal_for_steps(&response.steps) != Some(response.terminal) {
        return Err(ProtocolError::InvalidTerminalShape);
    }
    Ok(())
}

fn terminal_for_steps(steps: &[StepAcknowledgement]) -> Option<HelperTerminal> {
    let completed = steps
        .iter()
        .take_while(|step| step.terminal == StepTerminal::Completed)
        .count();
    if completed == steps.len() {
        return Some(HelperTerminal::Completed);
    }

    let failure = steps[completed].terminal;
    if failure == StepTerminal::NotStarted {
        return (completed == 0
            && steps
                .iter()
                .all(|step| step.terminal == StepTerminal::NotStarted))
        .then_some(HelperTerminal::PreStartCancelled);
    }
    if steps[completed + 1..]
        .iter()
        .any(|step| step.terminal != StepTerminal::NotStarted)
    {
        return None;
    }
    if completed > 0 {
        return Some(HelperTerminal::Partial);
    }
    match failure {
        StepTerminal::Cancelled => Some(HelperTerminal::Cancelled),
        StepTerminal::TimedOut => Some(HelperTerminal::TimedOut),
        StepTerminal::PermissionDenied => Some(HelperTerminal::PermissionDenied),
        StepTerminal::Failed => Some(HelperTerminal::Failed),
        StepTerminal::NotStarted | StepTerminal::Completed => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixedCommand {
    pub program: &'static str,
    pub args: Vec<&'static str>,
}

impl FixedCommand {
    pub fn new(program: &'static str, args: &[&'static str]) -> Self {
        Self {
            program,
            args: args.to_vec(),
        }
    }
}

pub trait HelperCommandExecutor: Send + Sync {
    fn execute(
        &self,
        command: FixedCommand,
        deadline: Instant,
        cancelled: &AtomicBool,
    ) -> StepTerminal;
}

pub trait PerformanceHelperClient: Send + Sync {
    fn execute(
        &self,
        operation: HelperOperation,
        timeout: Duration,
        cancelled: &AtomicBool,
    ) -> std::io::Result<HelperResponse>;
}

#[cfg(any(not(feature = "app-store"), test))]
trait HelperTransport: Send + Sync {
    type Session: HelperTransportSession;

    fn start(&self, request: &HelperRequest) -> std::io::Result<Self::Session>;
}

#[cfg(any(not(feature = "app-store"), test))]
trait HelperTransportSession {
    fn receive(&mut self, wait: Duration) -> std::io::Result<Option<HelperResponse>>;
    fn send_cancel(&mut self);
    fn invalidate(&mut self);
}

#[cfg(any(not(feature = "app-store"), test))]
fn execute_over_transport<T: HelperTransport>(
    operation: HelperOperation,
    timeout: Duration,
    cancelled: &AtomicBool,
    transport: T,
) -> std::io::Result<HelperResponse> {
    let caller_started = Instant::now();
    let request = HelperRequest::new(operation, timeout)
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid request"))?;
    let deadline = caller_started
        .checked_add(timeout)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid request"))?;
    execute_request_over_transport_until(request, cancelled, transport, deadline)
}

#[cfg(any(not(feature = "app-store"), test))]
fn execute_request_over_transport_until<T: HelperTransport>(
    request: HelperRequest,
    cancelled: &AtomicBool,
    transport: T,
    deadline: Instant,
) -> std::io::Result<HelperResponse> {
    let mut session = transport.start(&request)?;

    let mut cancel_sent = false;
    loop {
        let now = Instant::now();
        if now >= deadline {
            session.send_cancel();
            session.invalidate();
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "helper acknowledgement missing",
            ));
        }
        if cancelled.load(Ordering::SeqCst) && !cancel_sent {
            session.send_cancel();
            cancel_sent = true;
        }
        let wait = Duration::from_millis(25).min(deadline.saturating_duration_since(now));
        match session.receive(wait) {
            Ok(Some(response)) => {
                if Instant::now() >= deadline {
                    session.send_cancel();
                    session.invalidate();
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "helper acknowledgement missing",
                    ));
                }
                validate_response(&request, &response).map_err(|_| {
                    std::io::Error::new(std::io::ErrorKind::InvalidData, "helper response rejected")
                })?;
                return Ok(response);
            }
            Ok(None) => {}
            Err(error) => {
                session.send_cancel();
                session.invalidate();
                return Err(error);
            }
        }
    }
}

pub fn execute_validated_request(
    request: HelperRequest,
    executor: &dyn HelperCommandExecutor,
    cancelled: &AtomicBool,
) -> HelperResponse {
    execute_validated_request_at(request, executor, cancelled, unix_time_ms())
}

fn execute_validated_request_at(
    request: HelperRequest,
    executor: &dyn HelperCommandExecutor,
    cancelled: &AtomicBool,
    now_unix_ms: u64,
) -> HelperResponse {
    let step_specs: &[(HelperStep, &str, &[&str])] = match request.operation {
        HelperOperation::FlushDnsCache => &[
            (
                HelperStep::DnsCacheFlush,
                "/usr/bin/dscacheutil",
                &["-flushcache"],
            ),
            (
                HelperStep::MdnsResponderReload,
                "/usr/bin/killall",
                &["-HUP", "mDNSResponder"],
            ),
        ],
        HelperOperation::FreeUpMemory => &[(HelperStep::MemoryReclaim, "/usr/sbin/purge", &[])],
    };

    let remaining = match request.remaining_budget_at(now_unix_ms) {
        Ok(remaining) => remaining,
        Err(error) => {
            let first = if error == ProtocolError::ExpiredRequest {
                StepTerminal::TimedOut
            } else {
                StepTerminal::Failed
            };
            return HelperResponse {
                version: request.version,
                request_nonce: request.request_nonce,
                operation: request.operation,
                terminal: if first == StepTerminal::TimedOut {
                    HelperTerminal::TimedOut
                } else {
                    HelperTerminal::Failed
                },
                steps: step_specs
                    .iter()
                    .enumerate()
                    .map(|(index, (step, _, _))| {
                        StepAcknowledgement::new(
                            *step,
                            if index == 0 {
                                first
                            } else {
                                StepTerminal::NotStarted
                            },
                        )
                    })
                    .collect(),
            };
        }
    };

    if cancelled.load(Ordering::SeqCst) {
        return HelperResponse {
            version: request.version,
            request_nonce: request.request_nonce,
            operation: request.operation,
            terminal: HelperTerminal::PreStartCancelled,
            steps: step_specs
                .iter()
                .map(|(step, _, _)| StepAcknowledgement::new(*step, StepTerminal::NotStarted))
                .collect(),
        };
    }

    let deadline = Instant::now() + remaining;
    let mut steps = Vec::with_capacity(step_specs.len());
    let mut stopped = false;
    for (step, program, args) in step_specs {
        let terminal = if stopped {
            StepTerminal::NotStarted
        } else {
            executor.execute(FixedCommand::new(program, args), deadline, cancelled)
        };
        stopped |= terminal != StepTerminal::Completed;
        steps.push(StepAcknowledgement::new(*step, terminal));
    }

    let completed = steps
        .iter()
        .filter(|step| step.terminal == StepTerminal::Completed)
        .count();
    let first_failure = steps
        .iter()
        .find(|step| {
            !matches!(
                step.terminal,
                StepTerminal::Completed | StepTerminal::NotStarted
            )
        })
        .map(|step| step.terminal);
    let terminal = if completed == steps.len() {
        HelperTerminal::Completed
    } else if completed > 0 {
        HelperTerminal::Partial
    } else {
        match first_failure.unwrap_or(StepTerminal::Failed) {
            StepTerminal::Cancelled => HelperTerminal::Cancelled,
            StepTerminal::TimedOut => HelperTerminal::TimedOut,
            StepTerminal::PermissionDenied => HelperTerminal::PermissionDenied,
            StepTerminal::NotStarted | StepTerminal::Completed | StepTerminal::Failed => {
                HelperTerminal::Failed
            }
        }
    };
    HelperResponse {
        version: request.version,
        request_nonce: request.request_nonce,
        operation: request.operation,
        terminal,
        steps,
    }
}

pub struct ReplayGuard {
    capacity: usize,
    inner: Mutex<HashMap<[u8; REQUEST_NONCE_BYTES], u64>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg(any(not(feature = "app-store"), test))]
struct RequestCorrelation {
    version: u16,
    nonce: [u8; REQUEST_NONCE_BYTES],
    operation: HelperOperation,
}

#[cfg(any(not(feature = "app-store"), test))]
impl From<&HelperRequest> for RequestCorrelation {
    fn from(request: &HelperRequest) -> Self {
        Self {
            version: request.version,
            nonce: request.request_nonce,
            operation: request.operation,
        }
    }
}

/// Owns every execute correlation accepted from one authenticated XPC peer.
/// Unknown or cross-peer cancellation can only perform a lookup and therefore
/// cannot allocate state or gain authority over another peer's operation.
#[derive(Default)]
#[cfg(any(not(feature = "app-store"), test))]
struct PeerRequestState {
    invalidated: bool,
    owned: HashMap<RequestCorrelation, std::sync::Arc<AtomicBool>>,
}

#[derive(Default)]
#[cfg(any(not(feature = "app-store"), test))]
struct PeerRequestRegistry {
    state: Mutex<PeerRequestState>,
}

#[cfg(any(not(feature = "app-store"), test))]
impl PeerRequestRegistry {
    fn register(&self, request: &HelperRequest) -> Option<std::sync::Arc<AtomicBool>> {
        let key = RequestCorrelation::from(request);
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.invalidated || state.owned.contains_key(&key) {
            return None;
        }
        let cancelled = std::sync::Arc::new(AtomicBool::new(false));
        state.owned.insert(key, std::sync::Arc::clone(&cancelled));
        Some(cancelled)
    }

    fn cancel_owned(&self, request: &HelperRequest) -> bool {
        let key = RequestCorrelation::from(request);
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state
            .owned
            .get(&key)
            .is_some_and(|cancelled| !cancelled.swap(true, Ordering::SeqCst))
    }

    fn finish(&self, request: &HelperRequest) {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .owned
            .remove(&RequestCorrelation::from(request));
    }

    fn invalidate(&self) {
        let cancelled: Vec<_> = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.invalidated = true;
            state
                .owned
                .drain()
                .map(|(_, cancelled)| cancelled)
                .collect()
        };
        for token in cancelled {
            token.store(true, Ordering::SeqCst);
        }
    }

    #[cfg(test)]
    fn owned_count(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .owned
            .len()
    }
}

impl ReplayGuard {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            inner: Mutex::new(HashMap::new()),
        }
    }

    pub fn claim(&self, request: &HelperRequest) -> bool {
        self.claim_at(request, unix_time_ms())
    }

    pub fn claim_at(&self, request: &HelperRequest, now_unix_ms: u64) -> bool {
        if request.validate_execute_at(now_unix_ms).is_err() {
            return false;
        }
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        inner.retain(|_, expires_at| *expires_at >= now_unix_ms);
        if inner.contains_key(&request.request_nonce) {
            return false;
        }
        if inner.len() >= self.capacity {
            return false;
        }
        inner.insert(
            request.request_nonce,
            request.issued_at_unix_ms.saturating_add(MAX_REQUEST_AGE_MS),
        );
        true
    }
}

#[cfg(all(target_os = "macos", not(feature = "app-store")))]
pub mod macos {
    use super::*;
    use block::{Block, ConcreteBlock};
    use std::ffi::{c_char, c_void, CStr, CString};
    use std::io;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::ptr;
    use std::sync::{Arc, OnceLock};
    use std::time::Duration;

    const MACH_SERVICE: &str = "com.emeraldcore.performance-helper";
    const APP_SIGNING_ID: &str = "com.emeraldcore.app";
    const HELPER_SIGNING_ID: &str = "com.emeraldcore.performance-helper";
    const MESSAGE_EXECUTE: u64 = 1;
    const MESSAGE_CANCEL: u64 = 2;
    const XPC_CONNECTION_MACH_SERVICE_LISTENER: u64 = 1 << 0;
    const XPC_CONNECTION_MACH_SERVICE_PRIVILEGED: u64 = 1 << 1;
    const K_SEC_CS_SIGNING_INFORMATION: u32 = 1 << 1;
    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

    type XpcObject = *mut c_void;
    type XpcConnection = *mut c_void;
    type CFTypeRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFDictionaryRef = *const c_void;
    type SecCodeRef = *const c_void;

    extern "C" {
        static _xpc_type_connection: c_void;
        static _xpc_type_dictionary: c_void;
        static _xpc_type_error: c_void;
        fn xpc_connection_create_mach_service(
            name: *const c_char,
            queue: *mut c_void,
            flags: u64,
        ) -> XpcConnection;
        fn xpc_connection_set_event_handler(connection: XpcConnection, handler: *const c_void);
        fn xpc_connection_set_peer_code_signing_requirement(
            connection: XpcConnection,
            requirement: *const c_char,
        ) -> i32;
        fn xpc_connection_get_audit_token(connection: XpcConnection, token: *mut [u32; 8]);
        fn xpc_connection_resume(connection: XpcConnection);
        fn xpc_connection_cancel(connection: XpcConnection);
        fn xpc_connection_send_message(connection: XpcConnection, message: XpcObject);
        fn xpc_connection_send_message_with_reply(
            connection: XpcConnection,
            message: XpcObject,
            reply_queue: *mut c_void,
            handler: *const c_void,
        );
        fn xpc_dictionary_create(
            keys: *const *const c_char,
            values: *const XpcObject,
            count: usize,
        ) -> XpcObject;
        fn xpc_dictionary_create_reply(original: XpcObject) -> XpcObject;
        fn xpc_dictionary_get_remote_connection(dictionary: XpcObject) -> XpcConnection;
        fn xpc_dictionary_set_uint64(dictionary: XpcObject, key: *const c_char, value: u64);
        fn xpc_dictionary_get_uint64(dictionary: XpcObject, key: *const c_char) -> u64;
        fn xpc_dictionary_set_data(
            dictionary: XpcObject,
            key: *const c_char,
            bytes: *const c_void,
            length: usize,
        );
        fn xpc_dictionary_get_data(
            dictionary: XpcObject,
            key: *const c_char,
            length: *mut usize,
        ) -> *const c_void;
        fn xpc_get_type(object: XpcObject) -> *const c_void;
        fn xpc_retain(object: XpcObject) -> XpcObject;
        fn xpc_release(object: XpcObject);
    }

    #[link(name = "Security", kind = "framework")]
    extern "C" {
        static kSecCodeInfoTeamIdentifier: CFStringRef;
        fn SecCodeCopySelf(flags: u32, code: *mut SecCodeRef) -> i32;
        fn SecCodeCopySigningInformation(
            code: SecCodeRef,
            flags: u32,
            information: *mut CFDictionaryRef,
        ) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFDictionaryGetValue(dictionary: CFDictionaryRef, key: *const c_void) -> *const c_void;
        fn CFStringGetCString(
            string: CFStringRef,
            buffer: *mut c_char,
            buffer_size: isize,
            encoding: u32,
        ) -> bool;
        fn CFRelease(value: CFTypeRef);
    }

    #[link(name = "System")]
    extern "C" {
        fn dispatch_main() -> !;
    }

    fn key(value: &'static [u8]) -> *const c_char {
        value.as_ptr().cast()
    }

    fn event_handler_pointer(handler: &Block<(XpcObject,), ()>) -> *const c_void {
        (handler as *const Block<(XpcObject,), ()>).cast()
    }

    const KEY_KIND: &[u8] = b"kind\0";
    const KEY_VERSION: &[u8] = b"version\0";
    const KEY_NONCE: &[u8] = b"nonce\0";
    const KEY_OPERATION: &[u8] = b"operation\0";
    const KEY_TIMEOUT: &[u8] = b"timeout_ms\0";
    const KEY_ISSUED_AT: &[u8] = b"issued_at_unix_ms\0";
    const KEY_EXPIRES_AT: &[u8] = b"expires_at_unix_ms\0";
    const KEY_TERMINAL: &[u8] = b"terminal\0";
    const KEY_STEP_COUNT: &[u8] = b"step_count\0";
    const KEY_STEP_0: &[u8] = b"step_0\0";
    const KEY_STEP_0_TERMINAL: &[u8] = b"step_0_terminal\0";
    const KEY_STEP_1: &[u8] = b"step_1\0";
    const KEY_STEP_1_TERMINAL: &[u8] = b"step_1_terminal\0";
    const KEY_ACCEPTED: &[u8] = b"accepted\0";

    fn code_requirement(signing_id: &str) -> io::Result<CString> {
        let team = own_team_identifier()?;
        if !team.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "untrusted signing identity",
            ));
        }
        CString::new(format!(
            "anchor apple generic and identifier \"{signing_id}\" and certificate leaf[subject.OU] = \"{team}\""
        ))
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid signing requirement"))
    }

    fn own_team_identifier() -> io::Result<String> {
        unsafe {
            let mut code = ptr::null();
            if SecCodeCopySelf(0, &mut code) != 0 || code.is_null() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "missing code identity",
                ));
            }
            let mut information = ptr::null();
            let status =
                SecCodeCopySigningInformation(code, K_SEC_CS_SIGNING_INFORMATION, &mut information);
            CFRelease(code);
            if status != 0 || information.is_null() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "missing signing information",
                ));
            }
            let team = CFDictionaryGetValue(information, kSecCodeInfoTeamIdentifier.cast());
            if team.is_null() {
                CFRelease(information);
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "missing team identity",
                ));
            }
            let mut buffer = [0_i8; 128];
            let copied = CFStringGetCString(
                team,
                buffer.as_mut_ptr(),
                buffer.len() as isize,
                K_CF_STRING_ENCODING_UTF8,
            );
            CFRelease(information);
            if !copied {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid team identity",
                ));
            }
            Ok(CStr::from_ptr(buffer.as_ptr())
                .to_string_lossy()
                .into_owned())
        }
    }

    unsafe fn new_connection_at(
        service_name: &str,
        expected_peer: &str,
        flags: u64,
    ) -> io::Result<XpcConnection> {
        let service = CString::new(service_name)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid service name"))?;
        let connection =
            xpc_connection_create_mach_service(service.as_ptr(), ptr::null_mut(), flags);
        if connection.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "helper unavailable",
            ));
        }
        let requirement = match code_requirement(expected_peer) {
            Ok(requirement) => requirement,
            Err(error) => {
                xpc_connection_cancel(connection);
                return Err(error);
            }
        };
        if xpc_connection_set_peer_code_signing_requirement(connection, requirement.as_ptr()) != 0 {
            xpc_connection_cancel(connection);
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "helper trust failed",
            ));
        }
        Ok(connection)
    }

    unsafe fn new_connection(expected_peer: &str, flags: u64) -> io::Result<XpcConnection> {
        new_connection_at(MACH_SERVICE, expected_peer, flags)
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) struct AuthenticatedXpcPeer {
        pub uid: u32,
        pub audit_token: [u8; 32],
    }

    pub(crate) fn authenticated_xpc_team_identifier() -> io::Result<String> {
        own_team_identifier()
    }

    /// Runs a bounded data-only XPC listener whose accepted connections are
    /// constrained by Apple's designated-requirement machinery. The peer UID
    /// and audit token are always read from the kernel-owned XPC connection.
    pub(crate) fn run_authenticated_data_listener<F>(
        service_name: &'static str,
        expected_peer: &'static str,
        handler: F,
    ) -> i32
    where
        F: Fn(AuthenticatedXpcPeer, &[u8]) -> Option<Vec<u8>> + Send + Sync + 'static,
    {
        const KEY_PAYLOAD: &[u8] = b"payload\0";
        const MAX_PAYLOAD_BYTES: usize = 16 * 1024;

        let listener = unsafe {
            match new_connection_at(
                service_name,
                expected_peer,
                XPC_CONNECTION_MACH_SERVICE_LISTENER,
            ) {
                Ok(listener) => listener,
                Err(_) => return 78,
            }
        };
        let handler = Arc::new(handler);
        let connection_handler = ConcreteBlock::new(move |connection: XpcObject| {
            if unsafe { xpc_get_type(connection) } != ptr::addr_of!(_xpc_type_connection).cast() {
                return;
            }

            let mut token_words = [0_u32; 8];
            unsafe { xpc_connection_get_audit_token(connection, &mut token_words) };
            let mut audit_token = [0_u8; 32];
            for (index, word) in token_words.iter().enumerate() {
                audit_token[index * 4..(index + 1) * 4].copy_from_slice(&word.to_ne_bytes());
            }
            let peer = AuthenticatedXpcPeer {
                // audit_token_to_euid() resolves to the second audit-token word.
                uid: token_words[1],
                audit_token,
            };
            if peer.audit_token == [0; 32] {
                unsafe { xpc_connection_cancel(connection) };
                return;
            }

            let handler = Arc::clone(&handler);
            let message_handler = ConcreteBlock::new(move |message: XpcObject| unsafe {
                let message_type = xpc_get_type(message);
                if message_type != ptr::addr_of!(_xpc_type_dictionary).cast() {
                    return;
                }
                let mut payload_len = 0;
                let payload = xpc_dictionary_get_data(message, key(KEY_PAYLOAD), &mut payload_len);
                if payload.is_null() || payload_len == 0 || payload_len > MAX_PAYLOAD_BYTES {
                    return;
                }
                let request = std::slice::from_raw_parts(payload.cast::<u8>(), payload_len);
                let Some(response) = handler(peer, request) else {
                    return;
                };
                if response.is_empty() || response.len() > MAX_PAYLOAD_BYTES {
                    return;
                }
                let reply = xpc_dictionary_create_reply(message);
                if reply.is_null() {
                    return;
                }
                xpc_dictionary_set_data(
                    reply,
                    key(KEY_PAYLOAD),
                    response.as_ptr().cast(),
                    response.len(),
                );
                let remote = xpc_dictionary_get_remote_connection(message);
                if !remote.is_null() {
                    xpc_connection_send_message(remote, reply);
                }
                xpc_release(reply);
            })
            .copy();
            unsafe {
                xpc_connection_set_event_handler(
                    connection,
                    event_handler_pointer(&message_handler),
                );
                xpc_connection_resume(connection);
            }
        })
        .copy();
        unsafe {
            xpc_connection_set_event_handler(listener, event_handler_pointer(&connection_handler));
            xpc_connection_resume(listener);
            dispatch_main();
        }
    }

    /// Sends one bounded request to a code-signature-pinned peer and waits for
    /// its bounded response. Transport errors contain no peer payload data.
    pub(crate) fn request_authenticated_data(
        service_name: &str,
        expected_peer: &str,
        request: &[u8],
        timeout: Duration,
    ) -> io::Result<Vec<u8>> {
        const KEY_PAYLOAD: &[u8] = b"payload\0";
        const MAX_PAYLOAD_BYTES: usize = 16 * 1024;
        if request.is_empty() || request.len() > MAX_PAYLOAD_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid request size",
            ));
        }
        unsafe {
            let connection = new_connection_at(service_name, expected_peer, 0)?;
            let event_handler = ConcreteBlock::new(|_event: XpcObject| {}).copy();
            xpc_connection_set_event_handler(connection, event_handler_pointer(&event_handler));
            xpc_connection_resume(connection);

            let message = xpc_dictionary_create(ptr::null(), ptr::null(), 0);
            xpc_dictionary_set_data(
                message,
                key(KEY_PAYLOAD),
                request.as_ptr().cast(),
                request.len(),
            );
            let (sender, receiver) = std::sync::mpsc::sync_channel(1);
            let reply_handler = ConcreteBlock::new(move |reply: XpcObject| {
                let result = if xpc_get_type(reply) == ptr::addr_of!(_xpc_type_error).cast()
                    || xpc_get_type(reply) != ptr::addr_of!(_xpc_type_dictionary).cast()
                {
                    Err(io::Error::new(
                        io::ErrorKind::NotConnected,
                        "agent transport failed",
                    ))
                } else {
                    let mut response_len = 0;
                    let response =
                        xpc_dictionary_get_data(reply, key(KEY_PAYLOAD), &mut response_len);
                    if response.is_null() || response_len == 0 || response_len > MAX_PAYLOAD_BYTES {
                        Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "invalid agent response",
                        ))
                    } else {
                        Ok(
                            std::slice::from_raw_parts(response.cast::<u8>(), response_len)
                                .to_vec(),
                        )
                    }
                };
                let _ = sender.send(result);
            })
            .copy();
            xpc_connection_send_message_with_reply(
                connection,
                message,
                ptr::null_mut(),
                event_handler_pointer(&reply_handler),
            );
            xpc_release(message);

            let response = receiver.recv_timeout(timeout).map_err(|error| match error {
                std::sync::mpsc::RecvTimeoutError::Timeout => {
                    io::Error::new(io::ErrorKind::TimedOut, "agent timed out")
                }
                std::sync::mpsc::RecvTimeoutError::Disconnected => {
                    io::Error::new(io::ErrorKind::BrokenPipe, "agent transport failed")
                }
            });
            xpc_connection_cancel(connection);
            xpc_release(connection as XpcObject);
            response?
        }
    }

    unsafe fn request_message(request: &HelperRequest, kind: u64) -> XpcObject {
        let message = xpc_dictionary_create(ptr::null(), ptr::null(), 0);
        xpc_dictionary_set_uint64(message, key(KEY_KIND), kind);
        xpc_dictionary_set_uint64(message, key(KEY_VERSION), u64::from(request.version));
        xpc_dictionary_set_data(
            message,
            key(KEY_NONCE),
            request.request_nonce.as_ptr().cast(),
            request.request_nonce.len(),
        );
        xpc_dictionary_set_uint64(message, key(KEY_OPERATION), request.operation as u64);
        xpc_dictionary_set_uint64(message, key(KEY_TIMEOUT), request.timeout_ms);
        xpc_dictionary_set_uint64(message, key(KEY_ISSUED_AT), request.issued_at_unix_ms);
        xpc_dictionary_set_uint64(message, key(KEY_EXPIRES_AT), request.expires_at_unix_ms);
        message
    }

    fn parse_operation(value: u64) -> io::Result<HelperOperation> {
        match value {
            1 => Ok(HelperOperation::FlushDnsCache),
            2 => Ok(HelperOperation::FreeUpMemory),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid helper operation",
            )),
        }
    }

    fn parse_terminal(value: u64) -> io::Result<HelperTerminal> {
        match value {
            1 => Ok(HelperTerminal::Completed),
            2 => Ok(HelperTerminal::Partial),
            3 => Ok(HelperTerminal::PreStartCancelled),
            4 => Ok(HelperTerminal::Cancelled),
            5 => Ok(HelperTerminal::TimedOut),
            6 => Ok(HelperTerminal::PermissionDenied),
            7 => Ok(HelperTerminal::Failed),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid helper terminal",
            )),
        }
    }

    fn parse_step(value: u64) -> io::Result<HelperStep> {
        match value {
            1 => Ok(HelperStep::DnsCacheFlush),
            2 => Ok(HelperStep::MdnsResponderReload),
            3 => Ok(HelperStep::MemoryReclaim),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid helper step",
            )),
        }
    }

    fn parse_step_terminal(value: u64) -> io::Result<StepTerminal> {
        match value {
            0 => Ok(StepTerminal::NotStarted),
            1 => Ok(StepTerminal::Completed),
            2 => Ok(StepTerminal::Cancelled),
            3 => Ok(StepTerminal::TimedOut),
            4 => Ok(StepTerminal::PermissionDenied),
            5 => Ok(StepTerminal::Failed),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid helper step terminal",
            )),
        }
    }

    unsafe fn decode_envelope(
        message: XpcObject,
    ) -> io::Result<(u16, [u8; REQUEST_NONCE_BYTES], HelperOperation)> {
        if xpc_get_type(message) != ptr::addr_of!(_xpc_type_dictionary).cast() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid helper message",
            ));
        }
        let mut nonce_len = 0;
        let nonce_ptr = xpc_dictionary_get_data(message, key(KEY_NONCE), &mut nonce_len);
        if nonce_ptr.is_null() || nonce_len != REQUEST_NONCE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid helper nonce",
            ));
        }
        let mut request_nonce = [0; REQUEST_NONCE_BYTES];
        ptr::copy_nonoverlapping(
            nonce_ptr.cast::<u8>(),
            request_nonce.as_mut_ptr(),
            nonce_len,
        );
        let version = u16::try_from(xpc_dictionary_get_uint64(message, key(KEY_VERSION)))
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid helper version"))?;
        let operation = parse_operation(xpc_dictionary_get_uint64(message, key(KEY_OPERATION)))?;
        Ok((version, request_nonce, operation))
    }

    unsafe fn decode_request(message: XpcObject, allow_expired: bool) -> io::Result<HelperRequest> {
        let (version, request_nonce, operation) = decode_envelope(message)?;
        let request = HelperRequest {
            version,
            request_nonce,
            operation,
            timeout_ms: xpc_dictionary_get_uint64(message, key(KEY_TIMEOUT)),
            issued_at_unix_ms: xpc_dictionary_get_uint64(message, key(KEY_ISSUED_AT)),
            expires_at_unix_ms: xpc_dictionary_get_uint64(message, key(KEY_EXPIRES_AT)),
        };
        let validation = if allow_expired {
            request.validate_cancel_at(unix_time_ms())
        } else {
            request.validate()
        };
        validation
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid helper request"))?;
        Ok(request)
    }

    unsafe fn decode_response(message: XpcObject) -> io::Result<HelperResponse> {
        let (version, request_nonce, operation) = decode_envelope(message)?;
        let terminal = parse_terminal(xpc_dictionary_get_uint64(message, key(KEY_TERMINAL)))?;
        let count = xpc_dictionary_get_uint64(message, key(KEY_STEP_COUNT));
        if count == 0 || count > 2 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid helper acknowledgement",
            ));
        }
        let mut steps = Vec::with_capacity(count as usize);
        for (step_key, terminal_key) in [
            (KEY_STEP_0, KEY_STEP_0_TERMINAL),
            (KEY_STEP_1, KEY_STEP_1_TERMINAL),
        ]
        .into_iter()
        .take(count as usize)
        {
            steps.push(StepAcknowledgement::new(
                parse_step(xpc_dictionary_get_uint64(message, key(step_key)))?,
                parse_step_terminal(xpc_dictionary_get_uint64(message, key(terminal_key)))?,
            ));
        }
        Ok(HelperResponse {
            version,
            request_nonce,
            operation,
            terminal,
            steps,
        })
    }

    struct XpcHelperTransport;

    struct XpcHelperSession {
        connection: usize,
        request: HelperRequest,
        receiver: std::sync::mpsc::Receiver<io::Result<HelperResponse>>,
        invalidated: bool,
    }

    impl HelperTransport for XpcHelperTransport {
        type Session = XpcHelperSession;

        fn start(&self, request: &HelperRequest) -> io::Result<Self::Session> {
            unsafe {
                let connection =
                    new_connection(HELPER_SIGNING_ID, XPC_CONNECTION_MACH_SERVICE_PRIVILEGED)?;
                let event_handler = ConcreteBlock::new(|_event: XpcObject| {}).copy();
                xpc_connection_set_event_handler(connection, event_handler_pointer(&event_handler));
                xpc_connection_resume(connection);

                let (sender, receiver) = std::sync::mpsc::sync_channel(1);
                let reply_handler = ConcreteBlock::new(move |reply: XpcObject| {
                    let response = if xpc_get_type(reply) == ptr::addr_of!(_xpc_type_error).cast() {
                        Err(io::Error::new(
                            io::ErrorKind::NotConnected,
                            "helper transport failed",
                        ))
                    } else {
                        decode_response(reply)
                    };
                    let _ = sender.send(response);
                })
                .copy();
                let message = request_message(request, MESSAGE_EXECUTE);
                xpc_connection_send_message_with_reply(
                    connection,
                    message,
                    ptr::null_mut(),
                    event_handler_pointer(&reply_handler),
                );
                xpc_release(message);

                Ok(XpcHelperSession {
                    connection: connection as usize,
                    request: request.clone(),
                    receiver,
                    invalidated: false,
                })
            }
        }
    }

    impl HelperTransportSession for XpcHelperSession {
        fn receive(&mut self, wait: Duration) -> io::Result<Option<HelperResponse>> {
            match self.receiver.recv_timeout(wait) {
                Ok(response) => response.map(Some),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Ok(None),
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "helper transport failed",
                )),
            }
        }

        fn send_cancel(&mut self) {
            if self.invalidated {
                return;
            }
            unsafe {
                let connection = self.connection as XpcConnection;
                let message = request_message(&self.request, MESSAGE_CANCEL);
                xpc_connection_send_message(connection, message);
                xpc_release(message);
            }
        }

        fn invalidate(&mut self) {
            if self.invalidated {
                return;
            }
            self.invalidated = true;
            unsafe { xpc_connection_cancel(self.connection as XpcConnection) };
        }
    }

    impl Drop for XpcHelperSession {
        fn drop(&mut self) {
            self.invalidate();
            unsafe { xpc_release(self.connection as XpcObject) };
        }
    }

    pub fn execute(
        operation: HelperOperation,
        timeout: Duration,
        cancelled: &AtomicBool,
    ) -> io::Result<HelperResponse> {
        if cancelled.load(Ordering::SeqCst) {
            let request = HelperRequest::new(operation, timeout).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidInput, "invalid helper request")
            })?;
            let executor = SystemHelperCommandExecutor;
            return Ok(execute_validated_request(request, &executor, cancelled));
        }
        execute_over_transport(operation, timeout, cancelled, XpcHelperTransport)
    }

    #[derive(Debug, Default)]
    struct SystemHelperCommandExecutor;

    impl HelperCommandExecutor for SystemHelperCommandExecutor {
        fn execute(
            &self,
            command: FixedCommand,
            deadline: Instant,
            cancelled: &AtomicBool,
        ) -> StepTerminal {
            if cancelled.load(Ordering::SeqCst) {
                return StepTerminal::Cancelled;
            }
            let child = Command::new(command.program)
                .args(&command.args)
                .process_group(0)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            let mut child = match child {
                Ok(child) => child,
                Err(error)
                    if matches!(error.raw_os_error(), Some(libc::EACCES) | Some(libc::EPERM)) =>
                {
                    return StepTerminal::PermissionDenied;
                }
                Err(_) => return StepTerminal::Failed,
            };
            let process_group = child.id() as i32;
            let observation = loop {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        break ProcessObservation::LeaderExited {
                            status_success: status.success(),
                        };
                    }
                    Err(_) => break ProcessObservation::WaitError,
                    Ok(None) if cancelled.load(Ordering::SeqCst) => {
                        break ProcessObservation::Cancelled;
                    }
                    Ok(None) if Instant::now() >= deadline => {
                        break ProcessObservation::TimedOut;
                    }
                    Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                }
            };
            let mut group = SystemProcessGroup {
                child: &mut child,
                process_group,
            };
            finalize_process_group_control(&mut group, observation)
                .unwrap_or_else(|| contain_unresolved_process_group(&mut group))
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum ProcessObservation {
        LeaderExited { status_success: bool },
        WaitError,
        Cancelled,
        TimedOut,
    }

    pub(super) trait ProcessGroupControl {
        fn signal_group(&mut self, signal: i32) -> bool;
        fn try_reap_parent(&mut self) -> bool;
        fn group_exists(&mut self) -> bool;
        fn pause(&mut self);
        fn wait_for_parent(&mut self) -> bool;
    }

    struct SystemProcessGroup<'a> {
        child: &'a mut std::process::Child,
        process_group: i32,
    }

    impl ProcessGroupControl for SystemProcessGroup<'_> {
        fn signal_group(&mut self, signal: i32) -> bool {
            let result = unsafe { libc::kill(-self.process_group, signal) };
            result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        }

        fn try_reap_parent(&mut self) -> bool {
            matches!(self.child.try_wait(), Ok(Some(_)))
        }

        fn group_exists(&mut self) -> bool {
            let result = unsafe { libc::kill(-self.process_group, 0) };
            result == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
        }

        fn pause(&mut self) {
            std::thread::sleep(Duration::from_millis(10));
        }

        fn wait_for_parent(&mut self) -> bool {
            self.child.wait().is_ok()
        }
    }

    fn bounded_group_cleanup(
        group: &mut impl ProcessGroupControl,
        mut parent_reaped: bool,
    ) -> bool {
        const POLL_ATTEMPTS: usize = 20;

        if !group.signal_group(libc::SIGTERM) {
            return false;
        }
        for _ in 0..POLL_ATTEMPTS {
            if !parent_reaped {
                parent_reaped = group.try_reap_parent();
            }
            if !group.group_exists() {
                return parent_reaped || group.wait_for_parent();
            }
            group.pause();
        }

        if !group.signal_group(libc::SIGKILL) {
            return false;
        }
        for _ in 0..POLL_ATTEMPTS {
            if !parent_reaped {
                parent_reaped = group.try_reap_parent();
            }
            if !group.group_exists() {
                return parent_reaped || group.wait_for_parent();
            }
            group.pause();
        }
        false
    }

    #[cfg(test)]
    pub(super) fn terminate_group_and_reap_control(group: &mut impl ProcessGroupControl) -> bool {
        bounded_group_cleanup(group, false)
    }

    pub(super) fn finalize_process_group_control(
        group: &mut impl ProcessGroupControl,
        observation: ProcessObservation,
    ) -> Option<StepTerminal> {
        let (parent_reaped, intended_terminal, residual_is_failure) = match observation {
            ProcessObservation::LeaderExited { status_success } => {
                if !group.group_exists() {
                    return Some(if status_success {
                        StepTerminal::Completed
                    } else {
                        StepTerminal::Failed
                    });
                }
                (true, StepTerminal::Failed, true)
            }
            ProcessObservation::WaitError => (false, StepTerminal::Failed, false),
            ProcessObservation::Cancelled => (false, StepTerminal::Cancelled, false),
            ProcessObservation::TimedOut => (false, StepTerminal::TimedOut, false),
        };

        if !bounded_group_cleanup(group, parent_reaped) {
            return None;
        }

        Some(if residual_is_failure {
            StepTerminal::Failed
        } else {
            intended_terminal
        })
    }

    pub(super) fn contain_unresolved_process_group(
        group: &mut impl ProcessGroupControl,
    ) -> StepTerminal {
        // A terminal acknowledgement is withheld after bounded cleanup fails.
        // Keep the helper-owned supervisor alive and repeatedly force-kill until
        // both process-group emptiness and parent reaping are actually proven.
        let mut parent_reaped = false;
        loop {
            let _ = group.signal_group(libc::SIGKILL);
            if !parent_reaped {
                parent_reaped = group.try_reap_parent();
            }
            if !group.group_exists() && (parent_reaped || group.wait_for_parent()) {
                return StepTerminal::Failed;
            }
            group.pause();
        }
    }

    struct HelperServer {
        replay: ReplayGuard,
    }

    impl HelperServer {
        fn shared() -> Arc<Self> {
            static SERVER: OnceLock<Arc<HelperServer>> = OnceLock::new();
            Arc::clone(SERVER.get_or_init(|| {
                Arc::new(Self {
                    replay: ReplayGuard::new(4_096),
                })
            }))
        }

        unsafe fn handle(
            self: &Arc<Self>,
            message: XpcObject,
            peer_requests: &Arc<PeerRequestRegistry>,
        ) {
            if xpc_get_type(message) != ptr::addr_of!(_xpc_type_dictionary).cast() {
                return;
            }
            let kind = xpc_dictionary_get_uint64(message, key(KEY_KIND));
            let Ok(request) = decode_request(message, kind == MESSAGE_CANCEL) else {
                return;
            };
            if kind == MESSAGE_CANCEL {
                let accepted = peer_requests.cancel_owned(&request);
                send_cancel_ack(message, &request, accepted);
                return;
            }
            if kind != MESSAGE_EXECUTE || !self.replay.claim(&request) {
                return;
            }
            let Some(cancelled) = peer_requests.register(&request) else {
                return;
            };
            let peer_requests = Arc::clone(peer_requests);
            let retained = xpc_retain(message) as usize;
            std::thread::spawn(move || {
                let response = execute_validated_request(
                    request.clone(),
                    &SystemHelperCommandExecutor,
                    cancelled.as_ref(),
                );
                peer_requests.finish(&request);
                unsafe {
                    let retained = retained as XpcObject;
                    send_response(retained, &response);
                    xpc_release(retained);
                }
            });
        }
    }

    unsafe fn send_response(original: XpcObject, response: &HelperResponse) {
        let reply = xpc_dictionary_create_reply(original);
        if reply.is_null() {
            return;
        }
        xpc_dictionary_set_uint64(reply, key(KEY_KIND), MESSAGE_EXECUTE);
        xpc_dictionary_set_uint64(reply, key(KEY_VERSION), u64::from(response.version));
        xpc_dictionary_set_data(
            reply,
            key(KEY_NONCE),
            response.request_nonce.as_ptr().cast(),
            response.request_nonce.len(),
        );
        xpc_dictionary_set_uint64(reply, key(KEY_OPERATION), response.operation as u64);
        xpc_dictionary_set_uint64(reply, key(KEY_TERMINAL), response.terminal as u64);
        xpc_dictionary_set_uint64(reply, key(KEY_STEP_COUNT), response.steps.len() as u64);
        for (index, step) in response.steps.iter().enumerate() {
            let (step_key, terminal_key) = if index == 0 {
                (KEY_STEP_0, KEY_STEP_0_TERMINAL)
            } else {
                (KEY_STEP_1, KEY_STEP_1_TERMINAL)
            };
            xpc_dictionary_set_uint64(reply, key(step_key), step.step as u64);
            xpc_dictionary_set_uint64(reply, key(terminal_key), step.terminal as u64);
        }
        let remote = xpc_dictionary_get_remote_connection(original);
        if !remote.is_null() {
            xpc_connection_send_message(remote, reply);
        }
        xpc_release(reply);
    }

    unsafe fn send_cancel_ack(original: XpcObject, request: &HelperRequest, accepted: bool) {
        let reply = xpc_dictionary_create_reply(original);
        if reply.is_null() {
            return;
        }
        xpc_dictionary_set_uint64(reply, key(KEY_ACCEPTED), u64::from(accepted));
        xpc_dictionary_set_data(
            reply,
            key(KEY_NONCE),
            request.request_nonce.as_ptr().cast(),
            request.request_nonce.len(),
        );
        let remote = xpc_dictionary_get_remote_connection(original);
        if !remote.is_null() {
            xpc_connection_send_message(remote, reply);
        }
        xpc_release(reply);
    }

    #[no_mangle]
    pub extern "C" fn emerald_performance_helper_main() -> i32 {
        if unsafe { libc::geteuid() } != 0 {
            return 77;
        }
        let listener = unsafe {
            match new_connection(APP_SIGNING_ID, XPC_CONNECTION_MACH_SERVICE_LISTENER) {
                Ok(listener) => listener,
                Err(_) => return 78,
            }
        };
        let server = HelperServer::shared();
        let connection_handler = ConcreteBlock::new(move |connection: XpcObject| {
            if unsafe { xpc_get_type(connection) } != ptr::addr_of!(_xpc_type_connection).cast() {
                return;
            }
            let server = Arc::clone(&server);
            let peer_requests = Arc::new(PeerRequestRegistry::default());
            let message_handler = ConcreteBlock::new(move |message: XpcObject| {
                unsafe {
                    let message_type = xpc_get_type(message);
                    if message_type == ptr::addr_of!(_xpc_type_dictionary).cast() {
                        server.handle(message, &peer_requests);
                    } else if message_type == ptr::addr_of!(_xpc_type_error).cast() {
                        peer_requests.invalidate();
                    }
                };
            })
            .copy();
            unsafe {
                xpc_connection_set_event_handler(
                    connection,
                    event_handler_pointer(&message_handler),
                );
                xpc_connection_resume(connection);
            }
        })
        .copy();
        unsafe {
            xpc_connection_set_event_handler(listener, event_handler_pointer(&connection_handler));
            xpc_connection_resume(listener);
            dispatch_main();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    #[derive(Default)]
    struct FakeExecutor {
        calls: std::sync::Mutex<Vec<FixedCommand>>,
        outcomes: std::sync::Mutex<Vec<StepTerminal>>,
    }

    impl FakeExecutor {
        fn returning(outcomes: impl IntoIterator<Item = StepTerminal>) -> Self {
            let mut outcomes: Vec<_> = outcomes.into_iter().collect();
            outcomes.reverse();
            Self {
                outcomes: std::sync::Mutex::new(outcomes),
                ..Self::default()
            }
        }
    }

    impl HelperCommandExecutor for FakeExecutor {
        fn execute(
            &self,
            command: FixedCommand,
            _deadline: std::time::Instant,
            _cancelled: &AtomicBool,
        ) -> StepTerminal {
            self.calls.lock().unwrap().push(command);
            self.outcomes
                .lock()
                .unwrap()
                .pop()
                .unwrap_or(StepTerminal::Completed)
        }
    }

    fn request(operation: HelperOperation) -> HelperRequest {
        let issued_at_unix_ms = unix_time_ms();
        HelperRequest {
            version: PERFORMANCE_HELPER_PROTOCOL_VERSION,
            request_nonce: [0x5a; REQUEST_NONCE_BYTES],
            operation,
            timeout_ms: 15_000,
            issued_at_unix_ms,
            expires_at_unix_ms: issued_at_unix_ms + 15_000,
        }
    }

    #[test]
    fn same_session_cancel_before_active_work_sets_the_owned_token() {
        let peer = PeerRequestRegistry::default();
        let request = request(HelperOperation::FreeUpMemory);

        let cancelled = peer.register(&request).expect("execute owns correlation");
        assert!(peer.cancel_owned(&request));

        assert!(cancelled.load(Ordering::SeqCst));
        peer.finish(&request);
        assert_eq!(peer.owned_count(), 0);
    }

    #[test]
    fn cross_session_cancel_cannot_reach_an_owned_request() {
        let owner = PeerRequestRegistry::default();
        let other_peer = PeerRequestRegistry::default();
        let request = request(HelperOperation::FreeUpMemory);
        let cancelled = owner.register(&request).expect("execute owns correlation");

        assert!(!other_peer.cancel_owned(&request));
        assert!(!cancelled.load(Ordering::SeqCst));
        assert_eq!(other_peer.owned_count(), 0);
        assert_eq!(owner.owned_count(), 1);
    }

    #[test]
    fn unknown_late_and_post_completion_cancels_never_allocate_peer_state() {
        let peer = PeerRequestRegistry::default();
        let mut completed = request(HelperOperation::FreeUpMemory);
        completed.request_nonce[..8].copy_from_slice(&0_u64.to_le_bytes());
        peer.register(&completed).expect("execute owns correlation");
        peer.finish(&completed);
        assert!(!peer.cancel_owned(&completed));

        for index in 1_u64..=5_000 {
            let mut unknown = completed.clone();
            unknown.request_nonce[..8].copy_from_slice(&index.to_le_bytes());
            assert!(!peer.cancel_owned(&unknown));
        }

        assert_eq!(peer.owned_count(), 0);
    }

    #[test]
    fn protocol_is_versioned_bounded_and_has_exactly_two_operations() {
        assert_eq!(PERFORMANCE_HELPER_PROTOCOL_VERSION, 3);
        assert_eq!(
            HelperOperation::ALL,
            [
                HelperOperation::FlushDnsCache,
                HelperOperation::FreeUpMemory
            ]
        );
        assert!(request(HelperOperation::FlushDnsCache).validate().is_ok());

        let mut bad_version = request(HelperOperation::FlushDnsCache);
        bad_version.version += 1;
        assert_eq!(
            bad_version.validate(),
            Err(ProtocolError::UnsupportedVersion)
        );

        let mut unbounded = request(HelperOperation::FreeUpMemory);
        unbounded.timeout_ms = MAX_HELPER_TIMEOUT_MS + 1;
        assert_eq!(unbounded.validate(), Err(ProtocolError::InvalidTimeout));
    }

    #[test]
    fn dns_operation_owns_only_fixed_argv_and_reports_partial_step_truth() {
        let executor = FakeExecutor::returning([StepTerminal::Completed, StepTerminal::TimedOut]);
        let response = execute_validated_request(
            request(HelperOperation::FlushDnsCache),
            &executor,
            &AtomicBool::new(false),
        );

        assert_eq!(
            *executor.calls.lock().unwrap(),
            vec![
                FixedCommand::new("/usr/bin/dscacheutil", &["-flushcache"]),
                FixedCommand::new("/usr/bin/killall", &["-HUP", "mDNSResponder"]),
            ]
        );
        assert_eq!(response.terminal, HelperTerminal::Partial);
        assert_eq!(
            response.steps,
            vec![
                StepAcknowledgement::new(HelperStep::DnsCacheFlush, StepTerminal::Completed),
                StepAcknowledgement::new(HelperStep::MdnsResponderReload, StepTerminal::TimedOut),
            ]
        );
        assert_eq!(response.request_nonce, [0x5a; REQUEST_NONCE_BYTES]);
    }

    #[test]
    fn memory_operation_owns_only_fixed_purge_argv() {
        let executor = FakeExecutor::default();
        let response = execute_validated_request(
            request(HelperOperation::FreeUpMemory),
            &executor,
            &AtomicBool::new(false),
        );

        assert_eq!(
            *executor.calls.lock().unwrap(),
            vec![FixedCommand::new("/usr/sbin/purge", &[])]
        );
        assert_eq!(response.terminal, HelperTerminal::Completed);
        assert_eq!(response.steps.len(), 1);
        assert_eq!(response.steps[0].step, HelperStep::MemoryReclaim);
    }

    #[test]
    fn pre_start_cancel_has_no_side_effect_and_explicit_acknowledgement() {
        let executor = FakeExecutor::default();
        let cancelled = AtomicBool::new(true);

        let response = execute_validated_request(
            request(HelperOperation::FreeUpMemory),
            &executor,
            &cancelled,
        );

        assert!(executor.calls.lock().unwrap().is_empty());
        assert_eq!(response.terminal, HelperTerminal::PreStartCancelled);
        assert_eq!(response.steps[0].terminal, StepTerminal::NotStarted);
    }

    #[test]
    fn validator_rejects_cross_request_or_cross_operation_response() {
        let expected = request(HelperOperation::FreeUpMemory);
        let mut response = HelperResponse::completed_for(
            &expected,
            vec![StepAcknowledgement::new(
                HelperStep::MemoryReclaim,
                StepTerminal::Completed,
            )],
        );
        response.request_nonce[0] ^= 1;
        assert_eq!(
            validate_response(&expected, &response),
            Err(ProtocolError::CorrelationMismatch)
        );

        response.request_nonce = expected.request_nonce;
        response.operation = HelperOperation::FlushDnsCache;
        assert_eq!(
            validate_response(&expected, &response),
            Err(ProtocolError::CorrelationMismatch)
        );
    }

    #[test]
    fn validator_rejects_terminal_that_contradicts_step_acknowledgements() {
        let expected = request(HelperOperation::FlushDnsCache);
        let contradictory = HelperResponse {
            version: expected.version,
            request_nonce: expected.request_nonce,
            operation: expected.operation,
            terminal: HelperTerminal::Completed,
            steps: vec![
                StepAcknowledgement::new(HelperStep::DnsCacheFlush, StepTerminal::Completed),
                StepAcknowledgement::new(HelperStep::MdnsResponderReload, StepTerminal::TimedOut),
            ],
        };

        assert_eq!(
            validate_response(&expected, &contradictory),
            Err(ProtocolError::InvalidTerminalShape)
        );
    }

    #[test]
    fn replay_guard_rejects_a_nonce_after_its_first_execute_request() {
        let guard = ReplayGuard::new(32);
        let mut request = request(HelperOperation::FreeUpMemory);
        request.request_nonce = [7; REQUEST_NONCE_BYTES];
        assert!(guard.claim(&request));
        assert!(!guard.claim(&request));
    }

    #[test]
    fn protocol_rejects_stale_and_future_request_timestamps() {
        let now_ms = 1_000_000;
        let mut stale = request(HelperOperation::FreeUpMemory);
        stale.issued_at_unix_ms = now_ms - MAX_REQUEST_AGE_MS - 1;
        stale.expires_at_unix_ms = stale.issued_at_unix_ms + stale.timeout_ms;
        assert_eq!(
            stale.validate_execute_at(now_ms),
            Err(ProtocolError::StaleRequest)
        );

        let mut future = request(HelperOperation::FlushDnsCache);
        future.issued_at_unix_ms = now_ms + MAX_FUTURE_SKEW_MS + 1;
        future.expires_at_unix_ms = future.issued_at_unix_ms + future.timeout_ms;
        assert_eq!(
            future.validate_execute_at(now_ms),
            Err(ProtocolError::FutureRequest)
        );
    }

    #[test]
    fn execute_expiry_is_absolute_but_correlated_cancel_remains_valid() {
        let now_ms = 1_000_000;
        let mut request = request(HelperOperation::FreeUpMemory);
        request.issued_at_unix_ms = now_ms - 100;
        request.timeout_ms = 50;
        request.expires_at_unix_ms = now_ms - 50;

        assert_eq!(
            request.validate_execute_at(now_ms),
            Err(ProtocolError::ExpiredRequest)
        );
        assert_eq!(request.validate_cancel_at(now_ms), Ok(()));
    }

    #[test]
    fn replay_guard_fails_closed_at_capacity_without_reauthorizing_a_nonce() {
        let now_ms = 1_000_000;
        let mut first = request(HelperOperation::FreeUpMemory);
        first.request_nonce = [1; REQUEST_NONCE_BYTES];
        first.issued_at_unix_ms = now_ms;
        first.expires_at_unix_ms = now_ms + first.timeout_ms;
        let mut second = first.clone();
        second.request_nonce = [2; REQUEST_NONCE_BYTES];
        let mut pressure = first.clone();
        pressure.request_nonce = [3; REQUEST_NONCE_BYTES];
        let guard = ReplayGuard::new(2);

        assert!(guard.claim_at(&first, now_ms));
        assert!(guard.claim_at(&second, now_ms));
        assert!(!guard.claim_at(&pressure, now_ms));
        assert!(!guard.claim_at(&first, now_ms));

        let later = now_ms + MAX_REQUEST_AGE_MS + 1;
        assert!(!guard.claim_at(&first, later));
        pressure.issued_at_unix_ms = later;
        pressure.expires_at_unix_ms = later + pressure.timeout_ms;
        assert!(guard.claim_at(&pressure, later));
    }

    #[test]
    fn nonreplying_execute_and_cancel_transport_cannot_exceed_request_deadline() {
        #[derive(Default)]
        struct TransportState {
            active_sessions: std::sync::atomic::AtomicUsize,
            cancellations: std::sync::atomic::AtomicUsize,
            invalidations: std::sync::atomic::AtomicUsize,
            waited_nanos: std::sync::atomic::AtomicU64,
        }

        struct NonReplyingTransport {
            state: std::sync::Arc<TransportState>,
        }

        struct NonReplyingSession {
            state: std::sync::Arc<TransportState>,
            invalidated: bool,
        }

        impl HelperTransport for NonReplyingTransport {
            type Session = NonReplyingSession;

            fn start(&self, _request: &HelperRequest) -> std::io::Result<Self::Session> {
                self.state.active_sessions.fetch_add(1, Ordering::SeqCst);
                Ok(NonReplyingSession {
                    state: std::sync::Arc::clone(&self.state),
                    invalidated: false,
                })
            }
        }

        impl HelperTransportSession for NonReplyingSession {
            fn receive(&mut self, wait: Duration) -> std::io::Result<Option<HelperResponse>> {
                self.state
                    .waited_nanos
                    .fetch_add(wait.as_nanos() as u64, Ordering::SeqCst);
                std::thread::sleep(wait);
                Ok(None)
            }

            fn send_cancel(&mut self) {
                self.state.cancellations.fetch_add(1, Ordering::SeqCst);
            }

            fn invalidate(&mut self) {
                if !self.invalidated {
                    self.invalidated = true;
                    self.state.invalidations.fetch_add(1, Ordering::SeqCst);
                }
            }
        }

        impl Drop for NonReplyingSession {
            fn drop(&mut self) {
                self.invalidate();
                self.state.active_sessions.fetch_sub(1, Ordering::SeqCst);
            }
        }

        let state = std::sync::Arc::new(TransportState::default());

        let error = execute_over_transport(
            HelperOperation::FreeUpMemory,
            Duration::from_millis(40),
            &AtomicBool::new(false),
            NonReplyingTransport {
                state: std::sync::Arc::clone(&state),
            },
        )
        .expect_err("missing terminal acknowledgement must time out");

        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
        // The waits the transport was asked for, not the clock: they never pass the 40 ms timeout.
        let waited = Duration::from_nanos(state.waited_nanos.load(Ordering::SeqCst));
        assert!(waited <= Duration::from_millis(40), "{waited:?}");
        assert_eq!(state.cancellations.load(Ordering::SeqCst), 1);
        assert_eq!(state.invalidations.load(Ordering::SeqCst), 1);
        assert_eq!(state.active_sessions.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn backward_wall_clock_jump_cannot_extend_the_caller_monotonic_deadline() {
        struct DeadlineTransport(std::sync::Arc<std::sync::atomic::AtomicU64>);
        struct DeadlineSession(std::sync::Arc<std::sync::atomic::AtomicU64>);

        impl HelperTransport for DeadlineTransport {
            type Session = DeadlineSession;

            fn start(&self, _request: &HelperRequest) -> std::io::Result<Self::Session> {
                Ok(DeadlineSession(std::sync::Arc::clone(&self.0)))
            }
        }

        impl HelperTransportSession for DeadlineSession {
            fn receive(&mut self, wait: Duration) -> std::io::Result<Option<HelperResponse>> {
                self.0.fetch_add(wait.as_nanos() as u64, Ordering::SeqCst);
                std::thread::sleep(wait);
                Ok(None)
            }

            fn send_cancel(&mut self) {}
            fn invalidate(&mut self) {}
        }

        let mut request = request(HelperOperation::FreeUpMemory);
        request.timeout_ms = 5_000;
        request.expires_at_unix_ms = request.issued_at_unix_ms + 5_000;
        let waited_nanos = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let caller_deadline = Instant::now() + Duration::from_millis(40);

        let error = execute_request_over_transport_until(
            request,
            &AtomicBool::new(false),
            DeadlineTransport(std::sync::Arc::clone(&waited_nanos)),
            caller_deadline,
        )
        .expect_err("wall-clock expiry must not lengthen the caller deadline");

        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
        // The waits asked of the transport stay inside the caller's 40 ms, not the request's 5 s.
        let waited = Duration::from_nanos(waited_nanos.load(Ordering::SeqCst));
        assert!(waited <= Duration::from_millis(40), "{waited:?}");
    }

    #[test]
    fn late_helper_delivery_never_invokes_a_privileged_command() {
        let now_ms = 1_000_000;
        let mut expired = request(HelperOperation::FreeUpMemory);
        expired.issued_at_unix_ms = now_ms - 100;
        expired.timeout_ms = 50;
        expired.expires_at_unix_ms = now_ms - 50;
        let executor = FakeExecutor::default();

        let response =
            execute_validated_request_at(expired, &executor, &AtomicBool::new(false), now_ms);

        assert!(executor.calls.lock().unwrap().is_empty());
        assert_eq!(response.terminal, HelperTerminal::TimedOut);
        assert_eq!(response.steps[0].terminal, StepTerminal::TimedOut);
    }

    #[test]
    fn connection_invalidation_drains_and_cancels_every_owned_request() {
        let peer = PeerRequestRegistry::default();
        let mut first = request(HelperOperation::FreeUpMemory);
        first.request_nonce = [1; REQUEST_NONCE_BYTES];
        let mut second = first.clone();
        second.request_nonce = [2; REQUEST_NONCE_BYTES];
        let first_cancelled = peer.register(&first).expect("first correlation owned");
        let second_cancelled = peer.register(&second).expect("second correlation owned");

        peer.invalidate();

        assert!(first_cancelled.load(Ordering::SeqCst));
        assert!(second_cancelled.load(Ordering::SeqCst));
        assert_eq!(peer.owned_count(), 0);
        let mut late = first;
        late.request_nonce = [3; REQUEST_NONCE_BYTES];
        assert!(peer.register(&late).is_none());
    }

    #[cfg(all(target_os = "macos", not(feature = "app-store")))]
    #[test]
    fn try_wait_error_is_not_acknowledged_until_group_cleanup_is_proven() {
        #[derive(Default)]
        struct WaitErrorGroup {
            signals: Vec<i32>,
            group_checks: usize,
            parent_reaped: bool,
        }

        impl macos::ProcessGroupControl for WaitErrorGroup {
            fn signal_group(&mut self, signal: i32) -> bool {
                self.signals.push(signal);
                true
            }

            fn try_reap_parent(&mut self) -> bool {
                self.parent_reaped = true;
                true
            }

            fn group_exists(&mut self) -> bool {
                self.group_checks += 1;
                self.group_checks == 1
            }

            fn pause(&mut self) {}

            fn wait_for_parent(&mut self) -> bool {
                self.parent_reaped = true;
                true
            }
        }

        let mut group = WaitErrorGroup::default();
        let terminal =
            macos::finalize_process_group_control(&mut group, macos::ProcessObservation::WaitError);

        assert_eq!(terminal, Some(StepTerminal::Failed));
        assert_eq!(group.signals, vec![libc::SIGTERM]);
        assert!(group.parent_reaped);
        assert_eq!(group.group_checks, 2);
    }

    #[cfg(all(target_os = "macos", not(feature = "app-store")))]
    #[test]
    fn failed_group_cleanup_produces_no_terminal_acknowledgement() {
        #[derive(Default)]
        struct UncontainedGroup {
            signals: Vec<i32>,
        }

        impl macos::ProcessGroupControl for UncontainedGroup {
            fn signal_group(&mut self, signal: i32) -> bool {
                self.signals.push(signal);
                true
            }

            fn try_reap_parent(&mut self) -> bool {
                false
            }

            fn group_exists(&mut self) -> bool {
                true
            }

            fn pause(&mut self) {}

            fn wait_for_parent(&mut self) -> bool {
                false
            }
        }

        let mut group = UncontainedGroup::default();
        let terminal =
            macos::finalize_process_group_control(&mut group, macos::ProcessObservation::TimedOut);

        assert_eq!(terminal, None);
        assert_eq!(group.signals, vec![libc::SIGTERM, libc::SIGKILL]);
    }

    #[cfg(all(target_os = "macos", not(feature = "app-store")))]
    #[test]
    fn successful_leader_is_not_acknowledged_while_descendants_remain() {
        #[derive(Default)]
        struct ResidualGroup {
            signals: Vec<i32>,
            group_checks: usize,
        }

        impl macos::ProcessGroupControl for ResidualGroup {
            fn signal_group(&mut self, signal: i32) -> bool {
                self.signals.push(signal);
                true
            }

            fn try_reap_parent(&mut self) -> bool {
                panic!("the leader was already reaped")
            }

            fn group_exists(&mut self) -> bool {
                self.group_checks += 1;
                self.group_checks < 3
            }

            fn pause(&mut self) {}

            fn wait_for_parent(&mut self) -> bool {
                panic!("the leader was already reaped")
            }
        }

        let mut group = ResidualGroup::default();
        let terminal = macos::finalize_process_group_control(
            &mut group,
            macos::ProcessObservation::LeaderExited {
                status_success: true,
            },
        );

        assert_eq!(terminal, Some(StepTerminal::Failed));
        assert_eq!(group.signals, vec![libc::SIGTERM]);
        assert_eq!(group.group_checks, 3);
    }

    #[cfg(all(target_os = "macos", not(feature = "app-store")))]
    #[test]
    fn process_group_supervision_continues_after_leader_exit_until_group_is_empty() {
        #[derive(Default)]
        struct FakeGroup {
            signals: Vec<i32>,
            group_checks: usize,
            pauses: usize,
            waited_for_parent: bool,
        }

        impl macos::ProcessGroupControl for FakeGroup {
            fn signal_group(&mut self, signal: i32) -> bool {
                self.signals.push(signal);
                true
            }

            fn try_reap_parent(&mut self) -> bool {
                true
            }

            fn group_exists(&mut self) -> bool {
                self.group_checks += 1;
                self.group_checks < 3
            }

            fn pause(&mut self) {
                self.pauses += 1;
            }

            fn wait_for_parent(&mut self) -> bool {
                self.waited_for_parent = true;
                true
            }
        }

        let mut group = FakeGroup::default();
        macos::terminate_group_and_reap_control(&mut group);

        assert_eq!(group.signals, vec![libc::SIGTERM]);
        assert_eq!(group.group_checks, 3);
        assert_eq!(group.pauses, 2);
        assert!(!group.waited_for_parent);
    }

    #[cfg(all(target_os = "macos", not(feature = "app-store")))]
    #[test]
    fn bounded_group_supervision_does_not_wait_while_group_remains_live() {
        #[derive(Default)]
        struct StuckGroup {
            signals: Vec<i32>,
            waited_for_parent: bool,
        }

        impl macos::ProcessGroupControl for StuckGroup {
            fn signal_group(&mut self, signal: i32) -> bool {
                self.signals.push(signal);
                true
            }

            fn try_reap_parent(&mut self) -> bool {
                false
            }

            fn group_exists(&mut self) -> bool {
                true
            }

            fn pause(&mut self) {}

            fn wait_for_parent(&mut self) -> bool {
                self.waited_for_parent = true;
                true
            }
        }

        let mut group = StuckGroup::default();
        assert!(!macos::terminate_group_and_reap_control(&mut group));

        assert_eq!(group.signals, vec![libc::SIGTERM, libc::SIGKILL]);
        assert!(!group.waited_for_parent);
    }

    #[cfg(all(target_os = "macos", not(feature = "app-store")))]
    #[test]
    fn unresolved_group_containment_remembers_a_reaped_parent_until_descendants_exit() {
        #[derive(Default)]
        struct EventuallyContainedGroup {
            signals: Vec<i32>,
            reap_checks: usize,
            group_checks: usize,
            pauses: usize,
        }

        impl macos::ProcessGroupControl for EventuallyContainedGroup {
            fn signal_group(&mut self, signal: i32) -> bool {
                self.signals.push(signal);
                true
            }

            fn try_reap_parent(&mut self) -> bool {
                self.reap_checks += 1;
                self.reap_checks == 1
            }

            fn group_exists(&mut self) -> bool {
                self.group_checks += 1;
                self.group_checks < 3
            }

            fn pause(&mut self) {
                self.pauses += 1;
                assert!(self.pauses <= 2, "containment lost reaped-parent proof");
            }

            fn wait_for_parent(&mut self) -> bool {
                false
            }
        }

        let mut group = EventuallyContainedGroup::default();
        let terminal = macos::contain_unresolved_process_group(&mut group);

        assert_eq!(terminal, StepTerminal::Failed);
        assert_eq!(group.signals, vec![libc::SIGKILL; 3]);
        assert_eq!(group.pauses, 2);
    }

    #[test]
    fn app_store_xcode_project_does_not_package_privileged_performance_helper() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let project_spec = std::fs::read_to_string(root.join("emerald-gui/project.yml")).unwrap();
        let generated_project =
            std::fs::read_to_string(root.join("emerald-gui/EmeraldCore.xcodeproj/project.pbxproj"))
                .unwrap();

        for forbidden in [
            "EmeraldPerformanceHelper",
            "Library/LaunchServices",
            "Library/LaunchDaemons",
            "com.emeraldcore.performance-helper",
            "verify_performance_helper_signing.sh",
        ] {
            assert!(
                !project_spec.contains(forbidden),
                "App Store project spec packages {forbidden}"
            );
            assert!(
                !generated_project.contains(forbidden),
                "generated App Store project packages {forbidden}"
            );
        }
        assert!(project_spec.contains("CODE_SIGN_IDENTITY: \"Apple Distribution\""));
        assert!(!project_spec.contains("Developer ID Application"));
    }
}
