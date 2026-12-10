//! Subprocess execution with elevation and Flatpak host escaping.
//! Mirrors `pacify/runner.py`. Commands are always argv arrays, never a shell
//! (except the macOS administrator prompt, which needs an AppleScript string,
//! exactly as the Python version did).

use std::collections::HashMap;
use std::fmt;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug)]
pub struct CommandError {
    pub message: String,
    pub returncode: Option<i32>,
    pub output: String,
}

impl CommandError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            returncode: None,
            output: String::new(),
        }
    }
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for CommandError {}

pub type Result<T> = std::result::Result<T, CommandError>;

#[derive(Debug, Clone)]
pub struct Output {
    pub stdout: String,
    pub stderr: String,
    pub returncode: i32,
}

impl Output {
    pub fn combined(&self) -> String {
        [self.stdout.as_str(), self.stderr.as_str()]
            .iter()
            .filter(|part| !part.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_string()
    }
}

#[derive(Clone, Default)]
pub struct RunOptions {
    pub timeout_secs: u64,
    pub check: bool,
    pub env: Option<HashMap<String, String>>,
    pub privileged: bool,
}

impl RunOptions {
    pub fn new() -> Self {
        Self {
            timeout_secs: 60,
            check: true,
            env: None,
            privileged: false,
        }
    }
    pub fn timeout(mut self, secs: u64) -> Self {
        self.timeout_secs = secs;
        self
    }
    pub fn check(mut self, check: bool) -> Self {
        self.check = check;
        self
    }
    pub fn privileged(mut self) -> Self {
        self.privileged = true;
        self
    }
    pub fn env(mut self, env: HashMap<String, String>) -> Self {
        self.env = Some(env);
        self
    }
}

fn which(name: &str) -> Option<PathBuf> {
    if name.contains('/') || name.contains('\\') {
        let path = PathBuf::from(name);
        return if is_executable(&path) {
            Some(path)
        } else {
            None
        };
    }
    let path_var = std::env::var_os("PATH")?;
    let extensions: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".EXE;.CMD;.BAT;.COM".into())
            .split(';')
            .map(|s| s.to_lowercase())
            .collect()
    } else {
        vec![String::new()]
    };
    for dir in std::env::split_paths(&path_var) {
        for ext in &extensions {
            let candidate = dir.join(format!("{name}{ext}"));
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn is_executable(path: &PathBuf) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .map(|m| m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Locate an executable, honouring the Flatpak host escape like the original.
pub fn executable(name: &str) -> Option<String> {
    if std::env::var_os("FLATPAK_ID").is_some() && name != "flatpak-spawn" {
        let launcher = which("flatpak-spawn")?;
        let output = Command::new(&launcher)
            .args(["--host", "which", name])
            .output()
            .ok()?;
        if output.status.success() {
            let found = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !found.is_empty() {
                return Some(found);
            }
        }
        return None;
    }
    which(name).map(|p| p.to_string_lossy().into_owned())
}

fn is_root() -> bool {
    #[cfg(unix)]
    {
        // SAFETY: geteuid is always safe to call.
        unsafe { libc_geteuid() == 0 }
    }
    #[cfg(not(unix))]
    {
        false
    }
}

#[cfg(unix)]
unsafe fn libc_geteuid() -> u32 {
    extern "C" {
        fn geteuid() -> u32;
    }
    geteuid()
}

pub fn run(argv: &[String], options: &RunOptions) -> Result<Output> {
    if argv.is_empty() {
        return Err(CommandError::new("Cannot run an empty command"));
    }
    let mut command: Vec<String> = argv.to_vec();
    let elevate_windows = options.privileged && cfg!(windows);
    if options.privileged && !elevate_windows && !is_root() {
        if cfg!(target_os = "macos") {
            let shell_command = command
                .iter()
                .map(|arg| shell_quote(arg))
                .collect::<Vec<_>>()
                .join(" ")
                .replace('\\', "\\\\")
                .replace('"', "\\\"");
            command = vec![
                "osascript".into(),
                "-e".into(),
                format!("do shell script \"{shell_command}\" with administrator privileges"),
            ];
        } else if executable("pkexec").is_some() {
            command.insert(0, "pkexec".into());
        } else {
            return Err(CommandError::new(
                "System changes require PolicyKit authorization (pkexec is not installed).",
            ));
        }
    }
    if std::env::var_os("FLATPAK_ID").is_some() {
        let Some(launcher) = which("flatpak-spawn") else {
            return Err(CommandError::new(
                "This Flatpak build cannot reach host package managers because \
                 flatpak-spawn is unavailable.",
            ));
        };
        let mut wrapped = vec![launcher.to_string_lossy().into_owned(), "--host".into()];
        wrapped.extend(command);
        command = wrapped;
    }
    if executable(&command[0]).is_none() {
        return Err(CommandError::new(format!(
            "Required command is not installed: {}",
            command[0]
        )));
    }

    let result = if elevate_windows {
        run_windows_elevated(&command, options)?
    } else {
        run_plain(&command, options)?
    };

    if options.check && result.returncode != 0 {
        let output = result.combined();
        return Err(CommandError {
            message: if output.is_empty() {
                format!("{} exited with status {}", argv[0], result.returncode)
            } else {
                output.clone()
            },
            returncode: Some(result.returncode),
            output,
        });
    }
    Ok(result)
}

fn shell_quote(arg: &str) -> String {
    if !arg.is_empty()
        && arg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "@%_+=:,./-".contains(c))
    {
        arg.to_string()
    } else {
        format!("'{}'", arg.replace('\'', "'\"'\"'"))
    }
}

fn run_plain(argv: &[String], options: &RunOptions) -> Result<Output> {
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(env) = &options.env {
        cmd.envs(env);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| CommandError::new(format!("Could not run {}: {e}", argv[0])))?;

    // Drain both pipes on threads so a chatty command cannot deadlock us,
    // and enforce the timeout by polling. (The Python version relied on
    // subprocess.communicate for this.)
    let mut stdout_pipe = child.stdout.take().expect("stdout piped");
    let mut stderr_pipe = child.stderr.take().expect("stderr piped");
    let stdout_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout_pipe.read_to_end(&mut buf);
        buf
    });
    let stderr_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr_pipe.read_to_end(&mut buf);
        buf
    });

    let deadline = Instant::now() + Duration::from_secs(options.timeout_secs.max(1));
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(CommandError::new(format!("Command timed out: {}", argv[0])));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                return Err(CommandError::new(format!(
                    "Could not wait for {}: {e}",
                    argv[0]
                )))
            }
        }
    };
    let stdout = stdout_thread.join().unwrap_or_default();
    let stderr = stderr_thread.join().unwrap_or_default();
    Ok(Output {
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
        returncode: status.code().unwrap_or(-1),
    })
}

fn run_windows_elevated(argv: &[String], options: &RunOptions) -> Result<Output> {
    let Some(powershell) = which("powershell.exe").or_else(|| which("powershell")) else {
        return Err(CommandError::new(
            "Administrator authorization requires Windows PowerShell.",
        ));
    };
    let dir = std::env::temp_dir().join(format!("pacify-{}", std::process::id()));
    std::fs::create_dir_all(&dir)
        .map_err(|e| CommandError::new(format!("Could not create temp directory: {e}")))?;
    let stdout_path = dir.join("stdout.txt");
    let stderr_path = dir.join("stderr.txt");
    let payload = base64_encode(
        serde_json::json!({
            "executable": argv[0],
            "arguments": &argv[1..],
            "stdout": stdout_path.to_string_lossy(),
            "stderr": stderr_path.to_string_lossy(),
        })
        .to_string()
        .as_bytes(),
    );
    let script = format!(
        "$spec = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{payload}')) | ConvertFrom-Json\n\
         $process = Start-Process -FilePath $spec.executable -ArgumentList $spec.arguments -Verb RunAs -Wait -PassThru -RedirectStandardOutput $spec.stdout -RedirectStandardError $spec.stderr\n\
         exit $process.ExitCode"
    );
    let utf16: Vec<u8> = script
        .encode_utf16()
        .flat_map(|u| u.to_le_bytes())
        .collect();
    let encoded = base64_encode(&utf16);
    let inner = RunOptions {
        timeout_secs: options.timeout_secs,
        check: false,
        env: options.env.clone(),
        privileged: false,
    };
    let result = run_plain(
        &[
            powershell.to_string_lossy().into_owned(),
            "-NoProfile".into(),
            "-NonInteractive".into(),
            "-EncodedCommand".into(),
            encoded,
        ],
        &inner,
    );
    let file_stdout = std::fs::read_to_string(&stdout_path).unwrap_or_default();
    let file_stderr = std::fs::read_to_string(&stderr_path).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&dir);
    let result = result?;
    Ok(Output {
        stdout: file_stdout,
        stderr: format!("{}{}", result.stderr, file_stderr),
        returncode: result.returncode,
    })
}

pub fn base64_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        out.push(ALPHABET[(b[0] >> 2) as usize] as char);
        out.push(ALPHABET[(((b[0] & 3) << 4) | (b[1] >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(((b[1] & 15) << 2) | (b[2] >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[(b[2] & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_known_values() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
    }

    #[test]
    fn empty_command_is_rejected() {
        assert!(run(&[], &RunOptions::new()).is_err());
    }
}
