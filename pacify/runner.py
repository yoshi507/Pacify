import base64
import json
import os
import shlex
import shutil
import subprocess
import sys
import tempfile


class CommandError(RuntimeError):
    def __init__(self, message, returncode=None, output=""):
        super().__init__(message)
        self.returncode = returncode
        self.output = output


def executable(name):
    if os.environ.get("FLATPAK_ID") and name != "flatpak-spawn":
        launcher = shutil.which("flatpak-spawn")
        if not launcher:
            return None
        try:
            result = subprocess.run(
                [launcher, "--host", "which", name],
                check=False,
                capture_output=True,
                text=True,
                timeout=10,
            )
        except subprocess.TimeoutExpired:
            return None
        return result.stdout.strip() if result.returncode == 0 else None
    return shutil.which(name)


def run(argv, timeout=60, check=True, env=None, privileged=False):
    if not argv:
        raise CommandError("Cannot run an empty command")
    command = list(argv)
    elevate_windows = privileged and os.name == "nt"
    if privileged and not elevate_windows and hasattr(os, "geteuid") and os.geteuid() != 0:
        if sys.platform == "darwin":
            shell_command = shlex.join(command).replace("\\", "\\\\").replace('"', '\\"')
            command = [
                "osascript",
                "-e",
                f'do shell script "{shell_command}" with administrator privileges',
            ]
        elif executable("pkexec"):
            command.insert(0, "pkexec")
        else:
            raise CommandError(
                "System changes require PolicyKit authorization (pkexec is not installed)."
            )
    if os.environ.get("FLATPAK_ID"):
        launcher = shutil.which("flatpak-spawn")
        if not launcher:
            raise CommandError(
                "This Flatpak build cannot reach host package managers because "
                "flatpak-spawn is unavailable."
            )
        command = [launcher, "--host", *command]
    if not executable(command[0]):
        raise CommandError("Required command is not installed: " + command[0])
    try:
        if elevate_windows:
            result = _run_windows_elevated(command, timeout, env)
        else:
            result = subprocess.run(
                command,
                check=False,
                capture_output=True,
                text=True,
                timeout=timeout,
                env=env,
            )
    except subprocess.TimeoutExpired as error:
        raise CommandError(f"Command timed out: {argv[0]}") from error
    output = "\n".join(part for part in (result.stdout, result.stderr) if part).strip()
    if check and result.returncode:
        raise CommandError(
            output or f"{argv[0]} exited with status {result.returncode}",
            result.returncode,
            output,
        )
    return result


def _run_windows_elevated(argv, timeout, env):
    powershell = shutil.which("powershell.exe") or shutil.which("powershell")
    if not powershell:
        raise CommandError("Administrator authorization requires Windows PowerShell.")
    with tempfile.TemporaryDirectory(prefix="pacify-") as directory:
        stdout_path = os.path.join(directory, "stdout.txt")
        stderr_path = os.path.join(directory, "stderr.txt")
        payload = base64.b64encode(
            json.dumps(
                {
                    "executable": argv[0],
                    "arguments": argv[1:],
                    "stdout": stdout_path,
                    "stderr": stderr_path,
                }
            ).encode("utf-8")
        ).decode("ascii")
        script = (
            f"$spec = [Text.Encoding]::UTF8.GetString("
            f"[Convert]::FromBase64String('{payload}')) | ConvertFrom-Json\n"
            "$process = Start-Process -FilePath $spec.executable "
            "-ArgumentList $spec.arguments -Verb RunAs -Wait -PassThru "
            "-RedirectStandardOutput $spec.stdout -RedirectStandardError $spec.stderr\n"
            "exit $process.ExitCode"
        )
        encoded_script = base64.b64encode(script.encode("utf-16le")).decode("ascii")
        result = subprocess.run(
            [
                powershell,
                "-NoProfile",
                "-NonInteractive",
                "-EncodedCommand",
                encoded_script,
            ],
            check=False,
            capture_output=True,
            text=True,
            timeout=timeout,
            env=env,
        )
        output_parts = [result.stdout, result.stderr]
        for path in (stdout_path, stderr_path):
            try:
                with open(path, encoding="utf-8", errors="replace") as output_file:
                    output_parts.append(output_file.read())
            except OSError:
                pass
        result.stdout = output_parts[2]
        result.stderr = output_parts[1] + output_parts[3]
        return result
