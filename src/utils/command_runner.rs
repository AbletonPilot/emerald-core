//! Abstraction over [`std::process::Command`] for unit-testable external
//! command invocations.
//!
//! # Why
//!
//! 36+ files in this crate call `Command::new(...).output()` directly
//! (`brew`, `softwareupdate`, `pgrep`, `codesign`, `spctl`, `fdesetup`,
//! `plutil`, `security`, `networksetup`, `diskutil`, `mdfind`, etc.).
//! Those call sites cannot be unit-tested without the real binary present
//! on the build host, which makes CI brittle and coverage shallow.
//!
//! # What
//!
//! - [`CommandRunner`] — minimal, object-safe trait. Consumers accept
//!   `&dyn CommandRunner` (or `Box<dyn CommandRunner>` when owned).
//! - [`SystemCommandRunner`] — production implementation backed by
//!   `std::process::Command`. Stateless; instantiate once or per-call.
//! - [`CommandOutput`] — owned mirror of `std::process::Output` so the trait
//!   method can stay object-safe and easy to fake.
//! - `MockCommandRunner` — generated under `#[cfg(test)]` via `mockall`.
//!
//! # Migration plan
//!
//! Ported incrementally (see TODO §5.4). First consumer:
//! [`crate::updater::homebrew`]. Remaining call sites keep direct `Command`
//! usage until migrated; the trait imposes no runtime cost when unused.

use std::ffi::OsStr;
use std::io;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub const OSASCRIPT_PATH: &str = "/usr/bin/osascript";
pub const LAUNCHCTL_PATH: &str = "/bin/launchctl";
pub const BRCTL_PATH: &str = "/usr/bin/brctl";
pub const PLUGINKIT_PATH: &str = "/usr/bin/pluginkit";
pub const FDESETUP_PATH: &str = "/usr/bin/fdesetup";
pub const DISKUTIL_PATH: &str = "/usr/sbin/diskutil";
pub const SYSTEM_EXTENSIONS_CTL_PATH: &str = "/usr/bin/systemextensionsctl";
pub const PLIST_BUDDY_PATH: &str = "/usr/libexec/PlistBuddy";

/// Owned command output. Mirrors [`std::process::Output`] but keeps the trait
/// object-safe (no associated types) and gives mocks a simple `Clone` target.
#[derive(Debug, Clone)]
pub struct CommandOutput {
    /// Exit status code. `None` only if the child was terminated by a signal.
    pub status_code: Option<i32>,
    /// `true` when the child exited with status 0.
    pub success: bool,
    /// Raw stdout bytes.
    pub stdout: Vec<u8>,
    /// Raw stderr bytes.
    pub stderr: Vec<u8>,
}

impl CommandOutput {
    /// Borrow stdout as UTF-8, replacing invalid sequences with U+FFFD.
    #[must_use]
    pub fn stdout_str(&self) -> std::borrow::Cow<'_, str> {
        String::from_utf8_lossy(&self.stdout)
    }

    /// Borrow stderr as UTF-8, replacing invalid sequences with U+FFFD.
    #[must_use]
    pub fn stderr_str(&self) -> std::borrow::Cow<'_, str> {
        String::from_utf8_lossy(&self.stderr)
    }
}

impl From<std::process::Output> for CommandOutput {
    fn from(out: std::process::Output) -> Self {
        Self {
            status_code: out.status.code(),
            success: out.status.success(),
            stdout: out.stdout,
            stderr: out.stderr,
        }
    }
}

/// External command executor.
///
/// The trait takes `&[&OsStr]`-equivalent slices so call sites stay ergonomic
/// for both string literals and owned `String`s. Returns `io::Result` so
/// consumers don't need a new error enum — "binary missing" surfaces as
/// `ErrorKind::NotFound`, same as `std::process::Command`.
pub trait CommandRunner: Send + Sync {
    /// Invoke `program` with `args`, wait for completion, and collect stdout
    /// plus stderr. Does not inherit stdin; stdin is closed.
    fn run(&self, program: &str, args: &[&str]) -> io::Result<CommandOutput>;

    /// Like [`run`](Self::run) but aborts the child after `timeout` wall-clock
    /// time, returning an [`io::ErrorKind::TimedOut`] error instead of blocking.
    ///
    /// This exists for callers that shell out to commands which can stall on
    /// the network — notably `spctl --assess`, which performs online
    /// notarization / certificate-revocation checks. `std::process::Command`
    /// has no built-in timeout, so without this a single hung child freezes the
    /// whole scan.
    ///
    /// The default implementation ignores the timeout and delegates to
    /// [`run`](Self::run); test doubles inherit that behavior (and stay
    /// deterministic), while [`SystemCommandRunner`] overrides it to enforce a
    /// real deadline.
    fn run_with_timeout(
        &self,
        program: &str,
        args: &[&str],
        _timeout: Duration,
    ) -> io::Result<CommandOutput> {
        self.run(program, args)
    }

    /// Run a non-privileged child with both a wall-clock deadline and
    /// cooperative cancellation. Production implementations must terminate
    /// and reap the child before returning `Interrupted` or `TimedOut`.
    fn run_controlled(
        &self,
        program: &str,
        args: &[&str],
        timeout: Duration,
        is_cancelled: &dyn Fn() -> bool,
    ) -> io::Result<CommandOutput> {
        if is_cancelled() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "command cancelled",
            ));
        }
        let output = self.run_with_timeout(program, args, timeout)?;
        if is_cancelled() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "command cancelled",
            ));
        }
        Ok(output)
    }

    /// Run a shell command line WITH ADMINISTRATOR PRIVILEGES via macOS
    /// `osascript` ("do shell script ... with administrator privileges"), which
    /// presents the native authorization dialog and runs the command as root.
    ///
    /// This is how non-sandboxed Mac utilities elevate for operations like
    /// `purge`, `killall -HUP mDNSResponder`, `periodic`, and `tmutil
    /// deletelocalsnapshots` — without it those features fail with "Operation
    /// not permitted".
    ///
    /// `shell_command` must be an app-controlled, fixed command line (never
    /// interpolate untrusted input — there is no shell-quoting here). It is
    /// escaped only for the AppleScript string literal. If the user cancels the
    /// prompt, `osascript` exits non-zero (`success == false`).
    ///
    /// The default implementation delegates to [`run`](Self::run) so that test
    /// doubles can intercept the resulting `osascript` invocation.
    fn run_admin(&self, shell_command: &str) -> io::Result<CommandOutput> {
        let escaped = shell_command.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!("do shell script \"{escaped}\" with administrator privileges");
        self.run(OSASCRIPT_PATH, &["-e", &script])
    }

    /// Execute a fixed absolute executable with caller-supplied argv under the
    /// native administrator prompt. Each argv component is POSIX-shell quoted
    /// here so privileged callers never construct or interpolate shell text.
    fn run_privileged(&self, program: &str, args: &[&str]) -> io::Result<CommandOutput> {
        let script = privileged_osascript(program, args)?;
        self.run(OSASCRIPT_PATH, &["-e", &script])
    }

    /// Run fixed privileged argv with a deadline and cooperative cancellation.
    /// Implementations must terminate and reap any spawned authorization child
    /// before returning `TimedOut` or `Interrupted`.
    fn run_privileged_controlled(
        &self,
        program: &str,
        args: &[&str],
        _timeout: Duration,
        cancelled: &AtomicBool,
    ) -> io::Result<CommandOutput> {
        if cancelled.load(Ordering::SeqCst) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "privileged command cancelled",
            ));
        }
        self.run_privileged(program, args)
    }

    /// Deterministic in-process adapter used by injected test runners. The
    /// production system runner overrides this method with the authenticated
    /// privileged-helper transport, so release code never elevates arbitrary
    /// caller-provided program or argv.
    fn run_performance_controlled(
        &self,
        operation: crate::speed::performance_helper::HelperOperation,
        timeout: Duration,
        cancelled: &AtomicBool,
    ) -> io::Result<crate::speed::performance_helper::HelperResponse> {
        #[cfg(feature = "app-store")]
        {
            let _ = (operation, timeout, cancelled);
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "privileged performance actions are unavailable in the App Store edition",
            ))
        }

        #[cfg(not(feature = "app-store"))]
        {
            struct Adapter<'a, T: CommandRunner + ?Sized> {
                runner: &'a T,
                transport_error: std::sync::Mutex<Option<io::Error>>,
            }
            impl<T: CommandRunner + ?Sized> crate::speed::performance_helper::HelperCommandExecutor
                for Adapter<'_, T>
            {
                fn execute(
                    &self,
                    command: crate::speed::performance_helper::FixedCommand,
                    deadline: Instant,
                    cancelled: &AtomicBool,
                ) -> crate::speed::performance_helper::StepTerminal {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    match self.runner.run_privileged_controlled(
                        command.program,
                        &command.args,
                        remaining,
                        cancelled,
                    ) {
                        Ok(output) if output.success => {
                            crate::speed::performance_helper::StepTerminal::Completed
                        }
                        Ok(output) => {
                            crate::speed::tasks::classify_privileged_failure(&output.stderr).into()
                        }
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                            crate::speed::performance_helper::StepTerminal::Cancelled
                        }
                        Err(error) if error.kind() == io::ErrorKind::TimedOut => {
                            crate::speed::performance_helper::StepTerminal::TimedOut
                        }
                        Err(error) => {
                            *self
                                .transport_error
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(error);
                            crate::speed::performance_helper::StepTerminal::Failed
                        }
                    }
                }
            }

            let request = crate::speed::performance_helper::HelperRequest::new(operation, timeout)
                .map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidInput, "invalid helper request")
                })?;
            let adapter = Adapter {
                runner: self,
                transport_error: std::sync::Mutex::new(None),
            };
            let response = crate::speed::performance_helper::execute_validated_request(
                request, &adapter, cancelled,
            );
            let has_completed_step = response.steps.iter().any(|step| {
                step.terminal == crate::speed::performance_helper::StepTerminal::Completed
            });
            if !has_completed_step {
                if let Some(error) = adapter
                    .transport_error
                    .into_inner()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                {
                    return Err(error);
                }
            }
            Ok(response)
        }
    }
}

/// Default [`CommandRunner`] that shells out via [`std::process::Command`].
///
/// Stateless — cloning is cheap. Callers can hold a single shared instance
/// or construct one on demand.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemCommandRunner;

impl SystemCommandRunner {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl CommandRunner for SystemCommandRunner {
    fn run(&self, program: &str, args: &[&str]) -> io::Result<CommandOutput> {
        let args_os: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        Command::new(program)
            .args(args_os)
            .output()
            .map(CommandOutput::from)
    }

    fn run_with_timeout(
        &self,
        program: &str,
        args: &[&str],
        timeout: Duration,
    ) -> io::Result<CommandOutput> {
        let cancelled = AtomicBool::new(false);
        run_process_controlled(program, args, timeout, &cancelled)
    }

    fn run_controlled(
        &self,
        program: &str,
        args: &[&str],
        timeout: Duration,
        is_cancelled: &dyn Fn() -> bool,
    ) -> io::Result<CommandOutput> {
        run_process_controlled_with(program, args, timeout, is_cancelled)
    }

    fn run_privileged_controlled(
        &self,
        program: &str,
        args: &[&str],
        timeout: Duration,
        cancelled: &AtomicBool,
    ) -> io::Result<CommandOutput> {
        let script = privileged_osascript(program, args)?;
        run_process_controlled(OSASCRIPT_PATH, &["-e", &script], timeout, cancelled)
    }

    #[cfg(not(feature = "app-store"))]
    fn run_performance_controlled(
        &self,
        operation: crate::speed::performance_helper::HelperOperation,
        timeout: Duration,
        cancelled: &AtomicBool,
    ) -> io::Result<crate::speed::performance_helper::HelperResponse> {
        #[cfg(target_os = "macos")]
        {
            crate::speed::performance_helper::macos::execute(operation, timeout, cancelled)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (operation, timeout, cancelled);
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "privileged performance helper is available only on macOS",
            ))
        }
    }
}

fn privileged_osascript(program: &str, args: &[&str]) -> io::Result<String> {
    if !program.starts_with('/') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "privileged executable must be an absolute path",
        ));
    }
    fn quote(value: &str) -> String {
        format!("'{}'", value.replace('\'', "'\"'\"'"))
    }
    let command = std::iter::once(program)
        .chain(args.iter().copied())
        .map(quote)
        .collect::<Vec<_>>()
        .join(" ");
    let escaped = command.replace('\\', "\\\\").replace('"', "\\\"");
    Ok(format!(
        "do shell script \"{escaped}\" with administrator privileges"
    ))
}

fn run_process_controlled(
    program: &str,
    args: &[&str],
    timeout: Duration,
    cancelled: &AtomicBool,
) -> io::Result<CommandOutput> {
    run_process_controlled_with(program, args, timeout, &|| cancelled.load(Ordering::SeqCst))
}

fn run_process_controlled_with(
    program: &str,
    args: &[&str],
    timeout: Duration,
    is_cancelled: &dyn Fn() -> bool,
) -> io::Result<CommandOutput> {
    use std::io::Read;

    if is_cancelled() {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "command cancelled",
        ));
    }
    let args_os: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
    let mut child = Command::new(program)
        .args(args_os)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait()? {
            Some(status) => {
                let mut stdout = Vec::new();
                let mut stderr = Vec::new();
                if let Some(mut out) = child.stdout.take() {
                    let _ = out.read_to_end(&mut stdout);
                }
                if let Some(mut err) = child.stderr.take() {
                    let _ = err.read_to_end(&mut stderr);
                }
                return Ok(CommandOutput {
                    status_code: status.code(),
                    success: status.success(),
                    stdout,
                    stderr,
                });
            }
            None if is_cancelled() => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "command cancelled",
                ));
            }
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("{program} timed out after {timeout:?}"),
                ));
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// Hand-rolled mock for [`CommandRunner`]. Exposed under `#[cfg(any(test, feature = "test-util"))]`
/// so integration tests in `tests/` can import it alongside unit tests.
///
/// `mockall` was considered but its proc-macro can't express `args: &[&str]`
/// (a slice of borrowed references) without higher-ranked lifetimes, and the
/// matcher ergonomics suffered. The hand-rolled version is ~40 lines, has
/// zero dependencies, and matches by user predicate.
///
/// ```ignore
/// let mock = MockRunner::new();
/// mock.expect(|prog, args| prog == "brew" && args.first() == Some(&"outdated"))
///     .returns_ok("homebrew output");
/// // … drive code under test …
/// mock.verify_all_consumed();
/// ```
#[cfg(test)]
pub mod mock {
    use super::{CommandOutput, CommandRunner};
    use std::io;
    use std::sync::Mutex;

    type Matcher = Box<dyn Fn(&str, &[&str]) -> bool + Send>;
    type Response = Box<dyn FnMut(&str, &[&str]) -> io::Result<CommandOutput> + Send>;

    struct Expectation {
        matcher: Matcher,
        response: Response,
        /// `None` = unlimited, `Some(n)` = remaining allowed invocations.
        remaining: Option<usize>,
        matches_so_far: usize,
        label: &'static str,
    }

    /// Hand-rolled mock. Thread-safe (Mutex-guarded). Expectations are matched
    /// in insertion order — the first unexhausted matcher whose predicate
    /// returns `true` fires.
    pub struct MockRunner {
        expectations: Mutex<Vec<Expectation>>,
    }

    impl Default for MockRunner {
        fn default() -> Self {
            Self::new()
        }
    }

    impl MockRunner {
        #[must_use]
        pub fn new() -> Self {
            Self {
                expectations: Mutex::new(Vec::new()),
            }
        }

        /// Stage a new expectation. Chain `.returns_ok(...)` / `.returns(...)` /
        /// `.times(n)` on the returned builder.
        pub fn expect<F>(&self, matcher: F) -> Builder<'_>
        where
            F: Fn(&str, &[&str]) -> bool + Send + 'static,
        {
            Builder {
                mock: self,
                matcher: Box::new(matcher),
                remaining: None,
                label: "unnamed",
            }
        }

        /// Assert every bounded expectation was hit its full count. Call at
        /// end of test to catch "expected but never invoked" bugs.
        pub fn verify_all_consumed(&self) {
            let exps = self.expectations.lock().expect("mock mutex");
            for exp in exps.iter() {
                if let Some(rem) = exp.remaining {
                    assert_eq!(
                        rem, 0,
                        "expectation '{}' had {} unfulfilled invocations (matched {})",
                        exp.label, rem, exp.matches_so_far
                    );
                }
            }
        }
    }

    impl CommandRunner for MockRunner {
        fn run(&self, program: &str, args: &[&str]) -> io::Result<CommandOutput> {
            let mut exps = self.expectations.lock().expect("mock mutex");
            for exp in exps.iter_mut() {
                if matches!(exp.remaining, Some(0)) {
                    continue;
                }
                if (exp.matcher)(program, args) {
                    if let Some(r) = exp.remaining.as_mut() {
                        *r -= 1;
                    }
                    exp.matches_so_far += 1;
                    return (exp.response)(program, args);
                }
            }
            panic!("MockRunner: unexpected call program={program:?} args={args:?}");
        }

        /// Model privilege elevation as a synthetic `run("admin", &[cmd])` call
        /// so tests can assert on the elevated command line directly, without
        /// matching the production `osascript … administrator privileges` script.
        fn run_admin(&self, shell_command: &str) -> io::Result<CommandOutput> {
            self.run("admin", &[shell_command])
        }

        fn run_privileged(&self, program: &str, args: &[&str]) -> io::Result<CommandOutput> {
            let mut flattened = Vec::with_capacity(args.len() + 1);
            flattened.push(program);
            flattened.extend_from_slice(args);
            self.run("admin_argv", &flattened)
        }
    }

    /// Fluent builder returned by [`MockRunner::expect`].
    pub struct Builder<'a> {
        mock: &'a MockRunner,
        matcher: Matcher,
        remaining: Option<usize>,
        label: &'static str,
    }

    impl Builder<'_> {
        /// Limit how many times this expectation may fire.
        #[must_use]
        pub fn times(mut self, n: usize) -> Self {
            self.remaining = Some(n);
            self
        }

        /// Human-readable label for failure messages.
        #[must_use]
        pub fn named(mut self, label: &'static str) -> Self {
            self.label = label;
            self
        }

        /// Shortcut for a success response containing only `stdout`.
        pub fn returns_ok(self, stdout: impl Into<Vec<u8>>) {
            let bytes = stdout.into();
            self.returns(move |_, _| {
                Ok(CommandOutput {
                    status_code: Some(0),
                    success: true,
                    stdout: bytes.clone(),
                    stderr: Vec::new(),
                })
            });
        }

        /// Register the response closure and commit the expectation.
        pub fn returns<F>(self, response: F)
        where
            F: FnMut(&str, &[&str]) -> io::Result<CommandOutput> + Send + 'static,
        {
            let Builder {
                mock,
                matcher,
                remaining,
                label,
            } = self;
            mock.expectations
                .lock()
                .expect("mock mutex")
                .push(Expectation {
                    matcher,
                    response: Box::new(response),
                    remaining,
                    matches_so_far: 0,
                    label,
                });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::mock::MockRunner;
    use super::*;

    /// Records the (program, args) the DEFAULT `run_admin` delegates to, so we
    /// can verify the osascript invocation it builds (MockRunner overrides
    /// `run_admin`, so it can't exercise the default path).
    #[derive(Default)]
    struct Recorder {
        last: std::sync::Mutex<Option<(String, Vec<String>)>>,
    }
    impl CommandRunner for Recorder {
        fn run(&self, program: &str, args: &[&str]) -> io::Result<CommandOutput> {
            *self.last.lock().unwrap() = Some((
                program.to_string(),
                args.iter().map(|s| s.to_string()).collect(),
            ));
            Ok(CommandOutput {
                status_code: Some(0),
                success: true,
                stdout: Vec::new(),
                stderr: Vec::new(),
            })
        }
        // uses the default run_admin
    }

    #[test]
    fn run_admin_default_builds_osascript_admin_invocation() {
        let rec = Recorder::default();
        rec.run_admin("purge").unwrap();
        let (prog, args) = rec.last.lock().unwrap().clone().unwrap();
        assert_eq!(prog, OSASCRIPT_PATH);
        assert_eq!(
            args,
            vec![
                "-e".to_string(),
                "do shell script \"purge\" with administrator privileges".to_string()
            ]
        );
    }

    #[test]
    fn run_admin_default_escapes_quotes_and_backslashes() {
        let rec = Recorder::default();
        rec.run_admin(r#"echo "hi"\ok"#).unwrap();
        let (_, args) = rec.last.lock().unwrap().clone().unwrap();
        // Both the backslash and the double-quotes are escaped for the
        // AppleScript string literal.
        assert_eq!(
            args[1],
            r#"do shell script "echo \"hi\"\\ok" with administrator privileges"#
        );
    }

    #[test]
    fn privileged_argv_quotes_each_argument_and_uses_absolute_osascript() {
        let rec = Recorder::default();
        rec.run_privileged(
            "/usr/bin/systemextensionsctl",
            &[
                "uninstall",
                "X9E956P446",
                "com.example.vpn;touch /tmp/pwned",
            ],
        )
        .unwrap();
        let (program, args) = rec.last.lock().unwrap().clone().unwrap();
        assert_eq!(program, "/usr/bin/osascript");
        assert_eq!(args[0], "-e");
        assert_eq!(
            args[1],
            "do shell script \"'/usr/bin/systemextensionsctl' 'uninstall' 'X9E956P446' 'com.example.vpn;touch /tmp/pwned'\" with administrator privileges"
        );
    }

    #[test]
    fn controlled_privileged_script_quotes_metacharacters_as_one_argv_value() {
        let script = privileged_osascript(
            "/usr/bin/killall",
            &[
                "-HUP",
                "mDNSResponder; touch /tmp/not-executed",
                "quote'arg",
            ],
        )
        .unwrap();

        assert_eq!(
            script,
            "do shell script \"'/usr/bin/killall' '-HUP' 'mDNSResponder; touch /tmp/not-executed' 'quote'\\\"'\\\"'arg'\" with administrator privileges"
        );
    }

    #[test]
    fn controlled_privileged_script_rejects_relative_programs() {
        let error = privileged_osascript("killall", &["mDNSResponder"]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn command_output_from_process_output_preserves_fields() {
        let fake = std::process::Command::new("true")
            .output()
            .expect("spawn /usr/bin/true or BSD true");
        // Snapshot primitives before move — `std::process::Output` is not Clone.
        let expected_success = fake.status.success();
        let expected_code = fake.status.code();
        let expected_stdout = fake.stdout.clone();
        let expected_stderr = fake.stderr.clone();

        let co = CommandOutput::from(fake);
        assert_eq!(co.success, expected_success);
        assert_eq!(co.status_code, expected_code);
        assert_eq!(co.stdout, expected_stdout);
        assert_eq!(co.stderr, expected_stderr);
    }

    #[test]
    fn stdout_str_lossy_decodes_invalid_utf8() {
        let out = CommandOutput {
            status_code: Some(0),
            success: true,
            stdout: vec![0xFF, 0xFE, b'a'],
            stderr: Vec::new(),
        };
        // Cow::Owned because of replacement characters.
        let s = out.stdout_str();
        assert!(s.contains('a'));
    }

    #[test]
    fn system_runner_returns_ok_on_success() {
        let runner = SystemCommandRunner::new();
        // `/usr/bin/true` exits 0 on macOS and Linux.
        let out = runner.run("true", &[]).expect("spawn true");
        assert!(out.success);
        assert_eq!(out.status_code, Some(0));
    }

    #[test]
    fn system_runner_returns_nonzero_status_for_false() {
        let runner = SystemCommandRunner::new();
        let out = runner.run("false", &[]).expect("spawn false");
        assert!(!out.success);
        assert_eq!(out.status_code, Some(1));
    }

    #[test]
    fn system_runner_returns_err_for_missing_binary() {
        let runner = SystemCommandRunner::new();
        let err = runner
            .run("this-binary-should-not-exist-5f7c9", &[])
            .expect_err("missing binary should error");
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn run_with_timeout_captures_output_of_fast_command() {
        let runner = SystemCommandRunner::new();
        // `echo` exits well within the deadline; stdout must be captured.
        let out = runner
            .run_with_timeout("echo", &["hello"], Duration::from_secs(5))
            .expect("echo within timeout");
        assert!(out.success);
        assert_eq!(out.stdout_str().trim(), "hello");
    }

    /// A shell that would write `done` after a minute; a command killed before then never does.
    const WRITES_DONE_AFTER_A_MINUTE: &str = "sleep 60; : > \"$0\"";

    #[test]
    fn run_with_timeout_kills_and_errors_on_slow_command() {
        let runner = SystemCommandRunner::new();
        let dir = tempfile::tempdir().unwrap();
        let done = dir.path().join("done");
        let err = runner
            .run_with_timeout(
                "/bin/sh",
                &["-c", WRITES_DONE_AFTER_A_MINUTE, done.to_str().unwrap()],
                Duration::from_millis(100),
            )
            .expect_err("slow command should time out");
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        // Killed at the deadline, not waited for.
        assert!(!done.exists());
    }

    #[test]
    fn controlled_process_kills_and_reaps_on_cancellation() {
        let dir = tempfile::tempdir().unwrap();
        let (running, done) = (dir.path().join("running"), dir.path().join("done"));
        let cancelled = std::sync::Arc::new(AtomicBool::new(false));
        let returned = std::sync::Arc::new(AtomicBool::new(false));
        let (cancellation, finished, seen) = (
            std::sync::Arc::clone(&cancelled),
            std::sync::Arc::clone(&returned),
            running.clone(),
        );
        // Cancel once the command runs, not after a fixed delay.
        let canceller = std::thread::spawn(move || {
            while !seen.exists() && !finished.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            cancellation.store(true, Ordering::SeqCst);
        });
        let script = format!(": > \"$1\"; {WRITES_DONE_AFTER_A_MINUTE}");
        let result = run_process_controlled(
            "/bin/sh",
            &[
                "-c",
                &script,
                done.to_str().unwrap(),
                running.to_str().unwrap(),
            ],
            Duration::from_secs(600),
            &cancelled,
        );
        returned.store(true, Ordering::SeqCst);
        canceller.join().unwrap();

        let error = result.expect_err("cancelled process should not run to completion");
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert!(running.exists() && !done.exists());
    }

    #[test]
    fn public_controlled_runner_kills_and_reaps_on_cancellation() {
        let runner = super::SystemCommandRunner::new();
        let dir = tempfile::tempdir().unwrap();
        let done = dir.path().join("done");
        let polls = std::sync::atomic::AtomicUsize::new(0);

        let error = runner
            .run_controlled(
                "/bin/sh",
                &["-c", WRITES_DONE_AFTER_A_MINUTE, done.to_str().unwrap()],
                Duration::from_secs(600),
                &|| polls.fetch_add(1, Ordering::SeqCst) >= 2,
            )
            .expect_err("cooperative cancellation must stop the child");

        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert!(!done.exists());
        assert!(polls.load(Ordering::SeqCst) <= 4);
    }

    #[test]
    fn run_with_timeout_default_delegates_to_run() {
        // Recorder only implements `run`; the default `run_with_timeout` must
        // route through it (so test doubles stay deterministic).
        let rec = Recorder::default();
        rec.run_with_timeout("spctl", &["--status"], Duration::from_secs(1))
            .unwrap();
        let (prog, args) = rec.last.lock().unwrap().clone().unwrap();
        assert_eq!(prog, "spctl");
        assert_eq!(args, vec!["--status".to_string()]);
    }

    #[test]
    fn mock_runner_returns_staged_output() {
        let mock = MockRunner::new();
        mock.expect(|prog, args| prog == "brew" && args == ["--version"])
            .times(1)
            .named("brew --version")
            .returns_ok("Homebrew 4.2.0\n");

        let out = mock.run("brew", &["--version"]).expect("mock");
        assert!(out.success);
        assert_eq!(out.stdout_str().trim(), "Homebrew 4.2.0");
        mock.verify_all_consumed();
    }

    #[test]
    fn mock_runner_can_simulate_failure() {
        let mock = MockRunner::new();
        mock.expect(|_, _| true).returns(|_, _| {
            Ok(CommandOutput {
                status_code: Some(1),
                success: false,
                stdout: Vec::new(),
                stderr: b"Error: not installed".to_vec(),
            })
        });

        let out = mock.run("brew", &["outdated"]).unwrap();
        assert!(!out.success);
        assert!(out.stderr_str().contains("not installed"));
    }

    #[test]
    fn mock_runner_can_simulate_io_error() {
        let mock = MockRunner::new();
        mock.expect(|_, _| true)
            .returns(|_, _| Err(io::Error::new(io::ErrorKind::NotFound, "brew missing")));

        let err = mock.run("brew", &["--version"]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    #[should_panic(expected = "expectation 'brew' had 1 unfulfilled")]
    fn mock_verify_catches_unfired_expectations() {
        let mock = MockRunner::new();
        mock.expect(|prog, _| prog == "brew")
            .times(1)
            .named("brew")
            .returns_ok("");
        // Never invoke the mock — verify should panic.
        mock.verify_all_consumed();
    }

    #[test]
    #[should_panic(expected = "unexpected call")]
    fn mock_panics_on_unexpected_call() {
        let mock = MockRunner::new();
        let _ = mock.run("never-expected", &[]);
    }

    /// Exists as a compile-time check: trait must be object-safe so callers
    /// can accept `&dyn CommandRunner` / `Box<dyn CommandRunner>`.
    #[test]
    fn trait_is_object_safe() {
        let runner: Box<dyn CommandRunner> = Box::new(SystemCommandRunner::new());
        let _: &dyn CommandRunner = runner.as_ref();
    }
}
