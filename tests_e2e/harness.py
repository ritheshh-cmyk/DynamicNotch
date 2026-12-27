"""Opaque-box E2E test harness for DynamicNotch (Python 3.14 stdlib only).

Provides:
- Binary resolution (`DN_E2E_EXE` -> release -> debug -> optional prebuilt)
- Win32 pre-flight mutex/window guard (never disrupts user's desktop instance)
- Win32 Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) supervisor
- PID-verified `WM_COPYDATA` IPC (`0x4E4F5443`)
- Per-test isolated `TemporaryDirectory` (`APPDATA`, `LOCALAPPDATA`, `USERPROFILE`, `cwd`, staged exe)
- Local `ThreadingHTTPServer(("127.0.0.1", 0))` mocks (AI, Weather, Transfer)
- Win32 & OS oracles (window rect/rgn, exstyle, process CPU time, clipboard, power state, audio mute)
- Synthetic Win32 window input message helpers & wave/interactive decorators
"""

from __future__ import annotations

import ctypes
import functools
import http.server
import json
import os
import shutil
import socket
import subprocess
import tempfile
import threading
import time
import tomllib
import unittest
import urllib.parse
import uuid
import winreg
from ctypes import wintypes
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Callable

import contracts

# ---------------------------------------------------------------------------
# Win32 bindings (stdlib ctypes only)
# ---------------------------------------------------------------------------

_k32 = ctypes.WinDLL("kernel32", use_last_error=True)
_u32 = ctypes.WinDLL("user32", use_last_error=True)
# Match the notch's physical-pixel hit targets on scaled Windows displays.
# Without per-monitor DPI awareness, Windows virtualizes region bounds to 96 DPI.
if hasattr(_u32, "SetProcessDpiAwarenessContext"):
    _u32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))
_ole32 = ctypes.OleDLL("ole32")
_powrprof = ctypes.WinDLL("powrprof", use_last_error=True)

SYNCHRONIZE = 0x00100000
ERROR_FILE_NOT_FOUND = 2
ERROR_ACCESS_DENIED = 5
PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
CREATE_NEW_PROCESS_GROUP = 0x00000200
CREATE_NO_WINDOW = 0x08000000

WM_COPYDATA = 0x004A
WM_MOUSEMOVE = 0x0200
WM_LBUTTONDOWN = 0x0201
WM_LBUTTONUP = 0x0202
WM_MOUSEWHEEL = 0x020A
WM_KEYDOWN = 0x0100
WM_KEYUP = 0x0101
WM_CHAR = 0x0102

GWL_EXSTYLE = -20
SMTO_ABORTIFHUNG = 0x0002
JOB_OBJECT_EXTENDED_LIMIT_INFO = 9
JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE = 0x00002000

CF_UNICODETEXT = 13
CF_DIB = 8
GMEM_MOVEABLE = 0x0002

ES_SYSTEM_REQUIRED = 0x00000001
ES_DISPLAY_REQUIRED = 0x00000002


class COPYDATASTRUCT(ctypes.Structure):
    _fields_ = [
        ("dwData", ctypes.c_size_t),
        ("cbData", wintypes.DWORD),
        ("lpData", ctypes.c_void_p),
    ]


class RECT(ctypes.Structure):
    _fields_ = [
        ("left", wintypes.LONG),
        ("top", wintypes.LONG),
        ("right", wintypes.LONG),
        ("bottom", wintypes.LONG),
    ]


class FILETIME(ctypes.Structure):
    _fields_ = [
        ("dwLowDateTime", wintypes.DWORD),
        ("dwHighDateTime", wintypes.DWORD),
    ]


class IO_COUNTERS(ctypes.Structure):
    _fields_ = [
        ("ReadOperationCount", ctypes.c_uint64),
        ("WriteOperationCount", ctypes.c_uint64),
        ("OtherOperationCount", ctypes.c_uint64),
        ("ReadTransferCount", ctypes.c_uint64),
        ("WriteTransferCount", ctypes.c_uint64),
        ("OtherTransferCount", ctypes.c_uint64),
    ]


class JOBOBJECT_BASIC_LIMIT_INFORMATION(ctypes.Structure):
    _fields_ = [
        ("PerProcessUserTimeLimit", ctypes.c_int64),
        ("PerJobUserTimeLimit", ctypes.c_int64),
        ("LimitFlags", wintypes.DWORD),
        ("MinimumWorkingSetSize", ctypes.c_size_t),
        ("MaximumWorkingSetSize", ctypes.c_size_t),
        ("ActiveProcessLimit", wintypes.DWORD),
        ("Affinity", ctypes.c_size_t),
        ("PriorityClass", wintypes.DWORD),
        ("SchedulingClass", wintypes.DWORD),
    ]


class JOBOBJECT_EXTENDED_LIMIT_INFORMATION(ctypes.Structure):
    _fields_ = [
        ("BasicLimitInformation", JOBOBJECT_BASIC_LIMIT_INFORMATION),
        ("IoInfo", IO_COUNTERS),
        ("ProcessMemoryLimit", ctypes.c_size_t),
        ("JobMemoryLimit", ctypes.c_size_t),
        ("PeakProcessMemoryUsed", ctypes.c_size_t),
        ("PeakJobMemoryUsed", ctypes.c_size_t),
    ]


class BITMAPINFOHEADER(ctypes.Structure):
    _fields_ = [
        ("biSize", wintypes.DWORD),
        ("biWidth", wintypes.LONG),
        ("biHeight", wintypes.LONG),
        ("biPlanes", wintypes.WORD),
        ("biBitCount", wintypes.WORD),
        ("biCompression", wintypes.DWORD),
        ("biSizeImage", wintypes.DWORD),
        ("biXPelsPerMeter", wintypes.LONG),
        ("biYPelsPerMeter", wintypes.LONG),
        ("biClrUsed", wintypes.DWORD),
        ("biClrImportant", wintypes.DWORD),
    ]


class _GUID(ctypes.Structure):
    _fields_ = [
        ("Data1", ctypes.c_uint32),
        ("Data2", ctypes.c_uint16),
        ("Data3", ctypes.c_uint16),
        ("Data4", ctypes.c_ubyte * 8),
    ]

    @classmethod
    def from_str(cls, s: str) -> "_GUID":
        return cls.from_buffer_copy(uuid.UUID(s).bytes_le)


# Explicit Win32 signatures for pointer safety on 64-bit Python
_k32.OpenMutexW.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.LPCWSTR]
_k32.OpenMutexW.restype = wintypes.HANDLE
_k32.CloseHandle.argtypes = [wintypes.HANDLE]
_k32.CloseHandle.restype = wintypes.BOOL
_k32.CreateJobObjectW.argtypes = [ctypes.c_void_p, wintypes.LPCWSTR]
_k32.CreateJobObjectW.restype = wintypes.HANDLE
_k32.SetInformationJobObject.argtypes = [wintypes.HANDLE, ctypes.c_int, ctypes.c_void_p, wintypes.DWORD]
_k32.SetInformationJobObject.restype = wintypes.BOOL
_k32.AssignProcessToJobObject.argtypes = [wintypes.HANDLE, wintypes.HANDLE]
_k32.AssignProcessToJobObject.restype = wintypes.BOOL
_k32.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
_k32.OpenProcess.restype = wintypes.HANDLE
_k32.GetProcessTimes.argtypes = [
    wintypes.HANDLE,
    ctypes.POINTER(FILETIME),
    ctypes.POINTER(FILETIME),
    ctypes.POINTER(FILETIME),
    ctypes.POINTER(FILETIME),
]
_k32.GetProcessTimes.restype = wintypes.BOOL
_k32.GlobalAlloc.argtypes = [wintypes.UINT, ctypes.c_size_t]
_k32.GlobalAlloc.restype = wintypes.HGLOBAL
_k32.GlobalLock.argtypes = [wintypes.HGLOBAL]
_k32.GlobalLock.restype = ctypes.c_void_p
_k32.GlobalUnlock.argtypes = [wintypes.HGLOBAL]
_k32.GlobalUnlock.restype = wintypes.BOOL
_k32.GlobalFree.argtypes = [wintypes.HGLOBAL]
_k32.GlobalFree.restype = wintypes.HGLOBAL

_u32.FindWindowW.argtypes = [wintypes.LPCWSTR, wintypes.LPCWSTR]
_u32.FindWindowW.restype = wintypes.HWND
_u32.GetClassNameW.argtypes = [wintypes.HWND, wintypes.LPWSTR, ctypes.c_int]
_u32.GetClassNameW.restype = ctypes.c_int
_u32.GetWindowThreadProcessId.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)]
_u32.GetWindowThreadProcessId.restype = wintypes.DWORD
_u32.SendMessageTimeoutW.argtypes = [
    wintypes.HWND,
    wintypes.UINT,
    wintypes.WPARAM,
    wintypes.LPARAM,
    wintypes.UINT,
    wintypes.UINT,
    ctypes.POINTER(ctypes.c_size_t),
]
_u32.SendMessageTimeoutW.restype = ctypes.c_ssize_t
_u32.PostMessageW.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
_u32.PostMessageW.restype = wintypes.BOOL
_u32.GetWindowRect.argtypes = [wintypes.HWND, ctypes.POINTER(RECT)]
_u32.GetWindowRect.restype = wintypes.BOOL
_u32.GetWindowRgnBox.argtypes = [wintypes.HWND, ctypes.POINTER(RECT)]
_u32.GetWindowRgnBox.restype = ctypes.c_int
_u32.GetWindowLongW.argtypes = [wintypes.HWND, ctypes.c_int]
_u32.GetWindowLongW.restype = wintypes.LONG
_u32.IsWindowVisible.argtypes = [wintypes.HWND]
_u32.IsWindowVisible.restype = wintypes.BOOL
_u32.OpenClipboard.argtypes = [wintypes.HWND]
_u32.OpenClipboard.restype = wintypes.BOOL
_u32.CloseClipboard.argtypes = []
_u32.CloseClipboard.restype = wintypes.BOOL
_u32.EmptyClipboard.argtypes = []
_u32.EmptyClipboard.restype = wintypes.BOOL
_u32.GetClipboardData.argtypes = [wintypes.UINT]
_u32.GetClipboardData.restype = wintypes.HANDLE
_u32.SetClipboardData.argtypes = [wintypes.UINT, wintypes.HANDLE]
_u32.SetClipboardData.restype = wintypes.HANDLE
_u32.IsClipboardFormatAvailable.argtypes = [wintypes.UINT]
_u32.IsClipboardFormatAvailable.restype = wintypes.BOOL

_WNDENUMPROC = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
_u32.EnumWindows.argtypes = [_WNDENUMPROC, wintypes.LPARAM]
_u32.EnumWindows.restype = wintypes.BOOL

_powrprof.CallNtPowerInformation.argtypes = [
    ctypes.c_int,
    ctypes.c_void_p,
    wintypes.ULONG,
    ctypes.c_void_p,
    wintypes.ULONG,
]
_powrprof.CallNtPowerInformation.restype = ctypes.c_long


# ---------------------------------------------------------------------------
# Runtime configuration (set by runner.py or environment variables)
# ---------------------------------------------------------------------------


@dataclass
class RuntimeOptions:
    exe_override: Path | None = None
    allow_prebuilt: bool = False
    require_live: bool = False
    include_interactive: bool = False
    enabled_waves: set[str] | None = None  # None -> auto-detect from binary
    required_waves: set[str] = field(default_factory=set)


_RUNTIME = RuntimeOptions()


def configure_runtime(
    exe_override: str | Path | None = None,
    allow_prebuilt: bool | None = None,
    require_live: bool | None = None,
    include_interactive: bool | None = None,
    enabled_waves: set[str] | None = None,
    required_waves: set[str] | None = None,
) -> None:
    if exe_override is not None:
        _RUNTIME.exe_override = Path(exe_override)
    if allow_prebuilt is not None:
        _RUNTIME.allow_prebuilt = allow_prebuilt
    if require_live is not None:
        _RUNTIME.require_live = require_live
    if include_interactive is not None:
        _RUNTIME.include_interactive = include_interactive
    if enabled_waves is not None:
        _RUNTIME.enabled_waves = set(enabled_waves)
    if required_waves is not None:
        _RUNTIME.required_waves = set(required_waves)


def is_allow_prebuilt() -> bool:
    return _RUNTIME.allow_prebuilt or os.environ.get("DN_E2E_ALLOW_PREBUILT") == "1"


def is_require_live() -> bool:
    return _RUNTIME.require_live or os.environ.get("DN_E2E_REQUIRE_LIVE") == "1"


def is_include_interactive() -> bool:
    return _RUNTIME.include_interactive or os.environ.get("DN_E2E_INTERACTIVE") == "1"


# ---------------------------------------------------------------------------
# Binary resolution & capability probing
# ---------------------------------------------------------------------------


@dataclass(frozen=True)
class BinaryInfo:
    path: Path
    source: str  # "env" | "override" | "release" | "debug" | "prebuilt"


def resolve_binary(
    exe_override: str | Path | None = None,
    allow_prebuilt: bool | None = None,
) -> BinaryInfo:
    if exe_override:
        p = Path(exe_override)
        if not p.is_file():
            raise FileNotFoundError(f"Specified --exe does not exist: {p}")
        return BinaryInfo(p, "override")

    if _RUNTIME.exe_override is not None:
        p = _RUNTIME.exe_override
        if not p.is_file():
            raise FileNotFoundError(f"Configured exe does not exist: {p}")
        return BinaryInfo(p, "override")

    env_exe = os.environ.get("DN_E2E_EXE", "").strip()
    if env_exe:
        p = Path(env_exe)
        if not p.is_file():
            raise FileNotFoundError(f"DN_E2E_EXE does not exist: {p}")
        return BinaryInfo(p, "env")

    if contracts.RELEASE_EXE.is_file():
        return BinaryInfo(contracts.RELEASE_EXE, "release")
    if contracts.DEBUG_EXE.is_file():
        return BinaryInfo(contracts.DEBUG_EXE, "debug")

    allow_pb = is_allow_prebuilt() if allow_prebuilt is None else allow_prebuilt
    if allow_pb and contracts.PREBUILT_EXE.is_file():
        return BinaryInfo(contracts.PREBUILT_EXE, "prebuilt")

    raise FileNotFoundError(
        "No dynamic-notch.exe found in target/release or target/debug. "
        "Build with `cargo build --release` or pass `--allow-prebuilt` / DN_E2E_ALLOW_PREBUILT=1."
    )


def detect_binary_waves(exe_path: Path | None = None) -> set[str]:
    """Detect which waves (core, A, B, C) are compiled into the target binary."""
    if exe_path is None:
        try:
            exe_path = resolve_binary().path
        except FileNotFoundError:
            return {"core"}

    waves = contracts.detect_waves_from_binary_bytes(exe_path)
    # If isolated (no live desktop instance), we can also confirm from generated DEFAULT_TEMPLATE
    if not probe_live_instance().busy:
        try:
            with NotchInstance(exe_path=exe_path, seed_config=False) as inst:
                inst.start(timeout=6.0)
                cfg_path = inst.config_path
                if cfg_path.is_file():
                    waves |= contracts.detect_waves_from_config_text(
                        cfg_path.read_text(encoding="utf-8", errors="replace")
                    )
        except Exception:
            pass
    return waves


def get_active_waves() -> set[str]:
    if _RUNTIME.enabled_waves is not None:
        return set(_RUNTIME.enabled_waves)
    env_waves = os.environ.get("DN_E2E_WAVES", "").strip()
    if env_waves and env_waves.lower() != "auto":
        return {w.strip() for w in env_waves.split(",") if w.strip()}
    waves = detect_binary_waves()
    _RUNTIME.enabled_waves = set(waves)
    return waves


# ---------------------------------------------------------------------------
# Win32 Pre-flight Mutex / Window Guard
# ---------------------------------------------------------------------------


@dataclass(frozen=True)
class LiveInstanceStatus:
    busy: bool
    mutex_handle_nonzero: bool
    mutex_last_error: int
    hwnd: int


def probe_live_instance() -> LiveInstanceStatus:
    """Safely check if another DynamicNotch instance owns the session."""
    ctypes.set_last_error(0)
    h = _k32.OpenMutexW(SYNCHRONIZE, False, contracts.MUTEX_NAME)
    err = ctypes.get_last_error()
    mutex_exists = False
    if h:
        mutex_exists = True
        _k32.CloseHandle(h)
    elif err != ERROR_FILE_NOT_FOUND:
        # e.g., ERROR_ACCESS_DENIED (5) when Session 3 desktop process owns mutex
        mutex_exists = True

    hwnd = int(_u32.FindWindowW(contracts.WINDOW_CLASS, None) or 0)
    return LiveInstanceStatus(
        busy=bool(mutex_exists or hwnd),
        mutex_handle_nonzero=bool(h),
        mutex_last_error=err,
        hwnd=hwnd,
    )


def require_isolated_session(reason: str = "live DynamicNotch spawn") -> None:
    """Guard against touching a user's live desktop DynamicNotch instance."""
    status = probe_live_instance()
    if status.busy:
        msg = (
            f"Live DynamicNotch instance active (hwnd={status.hwnd}, "
            f"mutex_err={status.mutex_last_error}); refusing {reason} to protect desktop."
        )
        if is_require_live():
            raise AssertionError(f"--require-live active: {msg}")
        raise unittest.SkipTest(msg)


# ---------------------------------------------------------------------------
# Decorators for wave & interactive gating
# ---------------------------------------------------------------------------


def requires_wave(wave: str) -> Callable[[Callable[..., Any]], Callable[..., Any]]:
    """Gate a test by wave capability ('core', 'A', 'B', 'C')."""

    def decorator(fn: Callable[..., Any]) -> Callable[..., Any]:
        @functools.wraps(fn)
        def wrapper(self: Any, *args: Any, **kwargs: Any) -> Any:
            active = get_active_waves()
            if wave not in active:
                msg = f"Wave '{wave}' is not compiled/enabled in target binary (detected={sorted(active)})"
                if wave in _RUNTIME.required_waves:
                    self.fail(f"Required wave missing: {msg}")
                raise unittest.SkipTest(msg)
            return fn(self, *args, **kwargs)

        return wrapper

    return decorator


def interactive_only(reason: str = "requires interactive desktop session") -> Callable[[Callable[..., Any]], Callable[..., Any]]:
    """Skip tests requiring an interactive desktop unless --include-interactive is set."""

    def decorator(fn: Callable[..., Any]) -> Callable[..., Any]:
        @functools.wraps(fn)
        def wrapper(self: Any, *args: Any, **kwargs: Any) -> Any:
            if not is_include_interactive():
                raise unittest.SkipTest(f"Interactive-only test skipped ({reason}); pass --include-interactive to run.")
            return fn(self, *args, **kwargs)

        return wrapper

    return decorator


# ---------------------------------------------------------------------------
# Win32 Job Object supervisor
# ---------------------------------------------------------------------------


class Win32JobObject:
    """Guarantees child process termination when the job handle closes."""

    def __init__(self) -> None:
        self._handle: int | None = None
        h = _k32.CreateJobObjectW(None, None)
        if not h:
            raise OSError(f"CreateJobObjectW failed (err={ctypes.get_last_error()})")
        info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION()
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        ok = _k32.SetInformationJobObject(
            h,
            JOB_OBJECT_EXTENDED_LIMIT_INFO,
            ctypes.byref(info),
            ctypes.sizeof(info),
        )
        if not ok:
            err = ctypes.get_last_error()
            _k32.CloseHandle(h)
            raise OSError(f"SetInformationJobObject failed (err={err})")
        self._handle = int(h)

    def assign(self, process_handle: int) -> None:
        if not self._handle:
            raise RuntimeError("Job object already closed")
        ok = _k32.AssignProcessToJobObject(self._handle, int(process_handle))
        if not ok:
            raise OSError(f"AssignProcessToJobObject failed (err={ctypes.get_last_error()})")

    def close(self) -> None:
        if self._handle:
            _k32.CloseHandle(self._handle)
            self._handle = None

    def __enter__(self) -> "Win32JobObject":
        return self

    def __exit__(self, *_: Any) -> None:
        self.close()


# ---------------------------------------------------------------------------
# Isolated SUT Process Supervisor
# ---------------------------------------------------------------------------


def _remove_readonly_and_retry(func: Callable[[str], Any], path: str, exc_info: Any) -> None:
    try:
        os.chmod(path, 0o666)
        func(path)
    except OSError:
        pass


class NotchInstance:
    """Manages an isolated, Job-Object-supervised DynamicNotch test process."""

    def __init__(
        self,
        exe_path: Path | None = None,
        config_toml: str | None = None,
        config_overrides: dict[str, dict[str, Any]] | None = None,
        seed_config: bool = True,
        stage_exe: bool = False,
        extra_env: dict[str, str] | None = None,
        pre_files: dict[str, str | bytes] | None = None,
    ) -> None:
        self.exe_source = exe_path or resolve_binary().path
        if contracts.SIDECAR and not self.exe_source.samefile(os.environ["DN_E2E_EXE"]):
            raise RuntimeError("Isolated tests must use the verified executable")
        self.tmp_dir = Path(tempfile.mkdtemp(prefix="dn_e2e_"))
        self.appdata_root = self.tmp_dir / "appdata"
        self.localappdata_root = self.tmp_dir / "localappdata"
        self.profile_root = self.tmp_dir / "profile"
        self.work_dir = self.tmp_dir / "work"
        self.bin_dir = self.tmp_dir / "bin" / "sub" / "deep"
        self.app_dir = self.appdata_root / "DynamicNotch"
        for d in (self.appdata_root, self.localappdata_root, self.profile_root, self.work_dir, self.app_dir):
            d.mkdir(parents=True, exist_ok=True)

        if stage_exe:
            self.bin_dir.mkdir(parents=True, exist_ok=True)
            staged = self.bin_dir / "dynamic-notch.exe"
            shutil.copy2(self.exe_source, staged)
            self.exe_path = staged
        else:
            self.exe_path = self.exe_source

        self.config_path = self.app_dir / "config.toml"
        self.log_path = self.app_dir / "notch.log"
        self.notes_path = self.app_dir / "notes.json"
        self.shelf_path = self.app_dir / "shelf.json"

        if config_toml is not None:
            self.config_path.write_text(config_toml, encoding="utf-8")
        elif seed_config:
            self.config_path.write_text(
                contracts.build_safe_config_toml(overrides=config_overrides),
                encoding="utf-8",
            )

        if pre_files:
            for rel, content in pre_files.items():
                target = self.app_dir / rel
                target.parent.mkdir(parents=True, exist_ok=True)
                if isinstance(content, bytes):
                    target.write_bytes(content)
                else:
                    target.write_text(content, encoding="utf-8")

        self.extra_env = dict(extra_env or {})
        self.job: Win32JobObject | None = None
        self.proc: subprocess.Popen[bytes] | None = None
        self.hwnd: int = 0
        self._cleaned = False

    def build_env(self) -> dict[str, str]:
        env = os.environ.copy()
        for proxy_key in (
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
            "RPC_PROXY_DEST_OVERRIDE",
        ):
            env.pop(proxy_key, None)
        for secret_key in contracts.DOTENV_SECRET_KEYS:
            env.pop(secret_key, None)
        env["NO_PROXY"] = "127.0.0.1,localhost"
        env["APPDATA"] = str(self.appdata_root)
        env["LOCALAPPDATA"] = str(self.localappdata_root)
        env["USERPROFILE"] = str(self.profile_root)
        env["DN_DEBUG"] = "1"
        env.update(self.extra_env)
        env["DN_ISOLATED"] = "sidecar" if contracts.SIDECAR else "1"
        return env

    def start(self, args: list[str] | None = None, timeout: float = 8.0) -> "NotchInstance":
        require_isolated_session("spawning test dynamic-notch.exe")
        cmd = [str(self.exe_path)] + (args or [])
        self.job = Win32JobObject()
        self.proc = subprocess.Popen(
            cmd,
            cwd=str(self.work_dir),
            env=self.build_env(),
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            creationflags=CREATE_NEW_PROCESS_GROUP,
        )
        try:
            self.job.assign(int(self.proc._handle))  # type: ignore[attr-defined]
        except Exception:
            # Process may have exited immediately on fatal error; wait below will surface it
            pass

        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if self.proc.poll() is not None:
                out, err = self.proc.communicate(timeout=1.0)
                raise AssertionError(
                    f"dynamic-notch.exe exited prematurely (rc={self.proc.returncode}).\n"
                    f"log:\n{self.read_log()}\nstdout={out!r}\nstderr={err!r}"
                )
            log_text = self.read_log()
            hwnd = find_window_for_pid(self.proc.pid)
            if "started:" in log_text and hwnd:
                self.hwnd = hwnd
                return self
            time.sleep(0.05)

        raise TimeoutError(
            f"Timed out waiting for dynamic-notch.exe (pid={self.proc.pid}) readiness.\n"
            f"log:\n{self.read_log()}"
        )

    def send_ipc(self, args: list[str], timeout_ms: int = 2000) -> int:
        if not self.proc or self.proc.poll() is not None:
            raise AssertionError("Cannot send IPC: SUT process is not running")
        if not self.hwnd:
            self.hwnd = find_window_for_pid(self.proc.pid)
        if not self.hwnd:
            raise AssertionError("Cannot locate SUT DynamicNotch.Window HWND")
        owner_pid = get_window_pid(self.hwnd)
        if owner_pid != self.proc.pid:
            raise AssertionError(
                f"PID mismatch on DynamicNotch.Window: expected {self.proc.pid}, got {owner_pid}"
            )
        return send_copydata(self.hwnd, args, timeout_ms=timeout_ms)

    def run_cli_forward(
        self,
        args: list[str],
        stdin_text: str | None = None,
        timeout: float = 5.0,
    ) -> subprocess.CompletedProcess[str]:
        """Run a secondary CLI invocation forwarding to THIS isolated test instance."""
        if not self.proc or self.proc.poll() is not None or not self.hwnd:
            raise AssertionError("run_cli_forward requires an active isolated SUT instance")
        if get_window_pid(self.hwnd) != self.proc.pid:
            raise AssertionError("Safety abort: DynamicNotch.Window is not owned by this test process")
        return subprocess.run(
            [str(self.exe_path), *args],
            input=stdin_text,
            text=True,
            capture_output=True,
            cwd=str(self.work_dir),
            env=self.build_env(),
            timeout=timeout,
        )

    def read_log(self) -> str:
        if not self.log_path.is_file():
            return ""
        return self.log_path.read_text(encoding="utf-8", errors="replace")

    def wait_for_log(self, needle: str, timeout: float = 3.0, after_offset: int = 0) -> str:
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            txt = self.read_log()
            if needle in txt[after_offset:]:
                return txt
            time.sleep(0.05)
        raise TimeoutError(f"Timed out waiting for {needle!r} in notch.log:\n{self.read_log()}")

    def read_config_text(self) -> str:
        return self.config_path.read_text(encoding="utf-8", errors="replace")

    def read_config_toml(self) -> dict[str, Any]:
        return tomllib.loads(self.read_config_text())

    def write_config_text(self, text: str) -> None:
        # Ensure mtime advances even on coarse filesystem timestamps
        prev_mtime = self.config_path.stat().st_mtime_ns if self.config_path.exists() else 0
        self.config_path.write_text(text, encoding="utf-8")
        if self.config_path.stat().st_mtime_ns <= prev_mtime:
            now_ns = time.time_ns() + 20_000_000
            os.utime(self.config_path, ns=(now_ns, now_ns))

    def read_json(self, rel_path: str) -> Any:
        p = self.app_dir / rel_path
        return json.loads(p.read_text(encoding="utf-8"))

    def assert_no_panics(self) -> None:
        txt = self.read_log()
        for bad in ("PANIC:", "fatal:", "recovered from panic"):
            if bad in txt:
                raise AssertionError(f"Unexpected {bad!r} in notch.log:\n{txt}")

    def stop(self) -> None:
        if self.proc is not None:
            if self.proc.poll() is None and self.hwnd and get_window_pid(self.hwnd) == self.proc.pid:
                try:
                    send_copydata(self.hwnd, ["quit"], timeout_ms=1500)
                except Exception:
                    pass
                try:
                    self.proc.wait(timeout=3.0)
                except subprocess.TimeoutExpired:
                    pass
            if self.proc.poll() is None:
                try:
                    self.proc.terminate()
                    self.proc.wait(timeout=2.0)
                except Exception:
                    try:
                        self.proc.kill()
                        self.proc.wait(timeout=2.0)
                    except Exception:
                        pass
            for stream in (self.proc.stdout, self.proc.stderr):
                if stream is not None:
                    stream.close()
            self.proc = None

        if self.job is not None:
            self.job.close()
            self.job = None

        # Wait briefly for Local\DynamicNotch.SingleInstance mutex release
        deadline = time.monotonic() + 2.0
        while time.monotonic() < deadline:
            if not probe_live_instance().busy:
                break
            time.sleep(0.05)

    def cleanup(self) -> None:
        if self._cleaned:
            return
        self._cleaned = True
        try:
            self.stop()
        finally:
            if self.tmp_dir.exists():
                shutil.rmtree(self.tmp_dir, onexc=_remove_readonly_and_retry)

    def __enter__(self) -> "NotchInstance":
        return self

    def __exit__(self, *_: Any) -> None:
        self.cleanup()


def run_cli_oneshot(
    args: list[str],
    exe_path: Path | None = None,
    stdin_text: str | None = None,
    cwd: Path | None = None,
    env: dict[str, str] | None = None,
    timeout: float = 5.0,
    allow_with_live: bool = False,
) -> subprocess.CompletedProcess[str]:
    """Run a non-GUI CLI invocation (`--help` always safe; IPC guarded)."""
    if contracts.SIDECAR and (not args or args[0] not in contracts.HELP_FLAGS):
        raise unittest.SkipTest("Sidecar CLI tests must use NotchInstance.run_cli_forward")
    if not allow_with_live:
        require_isolated_session(f"CLI invocation {args!r}")
    exe = exe_path or resolve_binary().path
    run_env = os.environ.copy()
    run_env["NO_PROXY"] = "127.0.0.1,localhost"
    if env:
        run_env.update(env)
    return subprocess.run(
        [str(exe), *args],
        input=stdin_text,
        text=True,
        capture_output=True,
        cwd=str(cwd or contracts.TESTS_DIR),
        env=run_env,
        timeout=timeout,
    )


# ---------------------------------------------------------------------------
# Win32 Window, IPC, Process & OS Oracles
# ---------------------------------------------------------------------------


def get_window_pid(hwnd: int) -> int:
    pid = wintypes.DWORD(0)
    _u32.GetWindowThreadProcessId(int(hwnd), ctypes.byref(pid))
    return int(pid.value)


def find_window_for_pid(pid: int, class_name: str = contracts.WINDOW_CLASS) -> int:
    found: list[int] = []
    buf = ctypes.create_unicode_buffer(128)

    def _cb(hwnd: int, _lp: int) -> bool:
        if get_window_pid(hwnd) == pid:
            n = _u32.GetClassNameW(hwnd, buf, 128)
            if n > 0 and buf.value == class_name:
                found.append(int(hwnd))
                return False
        return True

    _u32.EnumWindows(_WNDENUMPROC(_cb), 0)
    return found[0] if found else 0


def send_copydata(hwnd: int, args: list[str], timeout_ms: int = 2000) -> int:
    payload = json.dumps(args).encode("utf-8")
    buf = ctypes.create_string_buffer(payload, len(payload))
    cds = COPYDATASTRUCT(
        dwData=contracts.COPYDATA_MAGIC,
        cbData=len(payload),
        lpData=ctypes.cast(buf, ctypes.c_void_p),
    )
    res = ctypes.c_size_t(0)
    ok = _u32.SendMessageTimeoutW(
        int(hwnd),
        WM_COPYDATA,
        0,
        ctypes.addressof(cds),
        SMTO_ABORTIFHUNG,
        timeout_ms,
        ctypes.byref(res),
    )
    if not ok:
        raise OSError(f"SendMessageTimeoutW(WM_COPYDATA) failed (err={ctypes.get_last_error()})")
    return int(res.value)


def get_window_rect(hwnd: int) -> tuple[int, int, int, int]:
    rc = RECT()
    if not _u32.GetWindowRect(int(hwnd), ctypes.byref(rc)):
        raise OSError(f"GetWindowRect failed (err={ctypes.get_last_error()})")
    return (int(rc.left), int(rc.top), int(rc.right), int(rc.bottom))


def get_window_rgn_box(hwnd: int) -> tuple[int, tuple[int, int, int, int]]:
    rc = RECT()
    rgn_type = int(_u32.GetWindowRgnBox(int(hwnd), ctypes.byref(rc)))
    return (rgn_type, (int(rc.left), int(rc.top), int(rc.right), int(rc.bottom)))


def wait_for_rgn_box(
    hwnd: int,
    predicate: Callable[[tuple[int, int, int, int]], bool],
    timeout: float = 2.5,
) -> tuple[int, int, int, int]:
    deadline = time.monotonic() + timeout
    last_box = (0, 0, 0, 0)
    while time.monotonic() < deadline:
        _, last_box = get_window_rgn_box(hwnd)
        if predicate(last_box):
            return last_box
        time.sleep(0.04)
    raise AssertionError(f"Window region box did not satisfy predicate within {timeout}s; last={last_box}")


def get_exstyle(hwnd: int) -> int:
    return int(_u32.GetWindowLongW(int(hwnd), GWL_EXSTYLE))


def has_noactivate(hwnd: int) -> bool:
    return bool(get_exstyle(hwnd) & contracts.WS_EX_NOACTIVATE)


def has_topmost(hwnd: int) -> bool:
    return bool(get_exstyle(hwnd) & contracts.WS_EX_TOPMOST)


def get_process_cpu_ms(pid: int) -> float:
    h = _k32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, int(pid))
    if not h:
        raise OSError(f"OpenProcess({pid}) failed (err={ctypes.get_last_error()})")
    try:
        ct, et, kt, ut = FILETIME(), FILETIME(), FILETIME(), FILETIME()
        if not _k32.GetProcessTimes(h, ctypes.byref(ct), ctypes.byref(et), ctypes.byref(kt), ctypes.byref(ut)):
            raise OSError(f"GetProcessTimes failed (err={ctypes.get_last_error()})")
        kernel_100ns = (kt.dwHighDateTime << 32) | kt.dwLowDateTime
        user_100ns = (ut.dwHighDateTime << 32) | ut.dwLowDateTime
        return (kernel_100ns + user_100ns) / 10_000.0
    finally:
        _k32.CloseHandle(h)


def _make_lparam(x: int, y: int) -> int:
    return ((y & 0xFFFF) << 16) | (x & 0xFFFF)


def post_mouse_move(hwnd: int, x: int, y: int) -> None:
    _u32.PostMessageW(int(hwnd), WM_MOUSEMOVE, 0, _make_lparam(x, y))


def post_click(hwnd: int, x: int, y: int, delay: float = 0.03) -> None:
    lp = _make_lparam(x, y)
    _u32.PostMessageW(int(hwnd), WM_LBUTTONDOWN, 0x0001, lp)
    time.sleep(delay)
    _u32.PostMessageW(int(hwnd), WM_LBUTTONUP, 0, lp)


def post_drag(hwnd: int, x1: int, y1: int, x2: int, y2: int, steps: int = 5) -> None:
    _u32.PostMessageW(int(hwnd), WM_LBUTTONDOWN, 0x0001, _make_lparam(x1, y1))
    for i in range(1, steps + 1):
        nx = int(x1 + (x2 - x1) * i / steps)
        ny = int(y1 + (y2 - y1) * i / steps)
        _u32.PostMessageW(int(hwnd), WM_MOUSEMOVE, 0x0001, _make_lparam(nx, ny))
        time.sleep(0.01)
    _u32.PostMessageW(int(hwnd), WM_LBUTTONUP, 0, _make_lparam(x2, y2))


def post_wheel(hwnd: int, delta: int, x: int = 100, y: int = 100) -> None:
    wp = ((delta & 0xFFFF) << 16)
    _u32.PostMessageW(int(hwnd), WM_MOUSEWHEEL, wp, _make_lparam(x, y))


def post_key(hwnd: int, vk: int) -> None:
    _u32.PostMessageW(int(hwnd), WM_KEYDOWN, vk, 0)
    _u32.PostMessageW(int(hwnd), WM_KEYUP, vk, 0)


def post_text(hwnd: int, text: str) -> None:
    for ch in text:
        _u32.PostMessageW(int(hwnd), WM_CHAR, ord(ch), 0)


# Clipboard helpers
_clip_hwnd: int = 0


def _get_clip_hwnd() -> int:
    global _clip_hwnd
    if _clip_hwnd and _u32.IsWindow(_clip_hwnd):
        return _clip_hwnd
    _u32.CreateWindowExW.argtypes = [
        wintypes.DWORD,
        wintypes.LPCWSTR,
        wintypes.LPCWSTR,
        wintypes.DWORD,
        ctypes.c_int,
        ctypes.c_int,
        ctypes.c_int,
        ctypes.c_int,
        wintypes.HWND,
        wintypes.HMENU,
        wintypes.HINSTANCE,
        ctypes.c_void_p,
    ]
    _u32.CreateWindowExW.restype = wintypes.HWND
    hwnd = _u32.CreateWindowExW(0, "STATIC", "dn_e2e_clip", 0, 0, 0, 0, 0, 0, 0, 0, None)
    _clip_hwnd = int(hwnd or 0)
    return _clip_hwnd


def _open_clipboard_retry(retries: int = 10) -> None:
    owner = _get_clip_hwnd()
    for _ in range(retries):
        if _u32.OpenClipboard(owner):
            return
        if owner and _u32.OpenClipboard(0):
            return
        time.sleep(0.02)
    raise OSError(f"OpenClipboard failed (err={ctypes.get_last_error()})")


def clipboard_clear() -> None:
    _open_clipboard_retry()
    try:
        _u32.EmptyClipboard()
    finally:
        _u32.CloseClipboard()


def clipboard_set_text(text: str) -> None:
    data = (text + "\0").encode("utf-16-le")
    for attempt in range(8):
        _open_clipboard_retry()
        try:
            _u32.EmptyClipboard()
            hmem = _k32.GlobalAlloc(GMEM_MOVEABLE, len(data))
            if not hmem:
                raise MemoryError("GlobalAlloc failed")
            ptr = _k32.GlobalLock(hmem)
            try:
                ctypes.memmove(ptr, data, len(data))
            finally:
                _k32.GlobalUnlock(hmem)
            if _u32.SetClipboardData(CF_UNICODETEXT, hmem):
                return
            err = ctypes.get_last_error()
            _k32.GlobalFree(hmem)
            if attempt == 7:
                raise OSError(f"SetClipboardData failed (err={err})")
        finally:
            _u32.CloseClipboard()
        time.sleep(0.06)


def clipboard_get_text() -> str | None:
    if not _u32.IsClipboardFormatAvailable(CF_UNICODETEXT):
        return None
    _open_clipboard_retry()
    try:
        hmem = _u32.GetClipboardData(CF_UNICODETEXT)
        if not hmem:
            return None
        ptr = _k32.GlobalLock(hmem)
        if not ptr:
            return None
        try:
            return ctypes.wstring_at(ptr)
        finally:
            _k32.GlobalUnlock(hmem)
    finally:
        _u32.CloseClipboard()


def clipboard_set_dummy_dib() -> None:
    """Put a minimal 1x1 32-bit DIB image (no text) on the clipboard."""
    hdr = BITMAPINFOHEADER()
    hdr.biSize = ctypes.sizeof(BITMAPINFOHEADER)
    hdr.biWidth = 1
    hdr.biHeight = 1
    hdr.biPlanes = 1
    hdr.biBitCount = 32
    hdr.biSizeImage = 4
    payload = bytes(hdr) + b"\xff\x00\x00\xff"
    _open_clipboard_retry()
    try:
        _u32.EmptyClipboard()
        hmem = _k32.GlobalAlloc(GMEM_MOVEABLE, len(payload))
        ptr = _k32.GlobalLock(hmem)
        try:
            ctypes.memmove(ptr, payload, len(payload))
        finally:
            _k32.GlobalUnlock(hmem)
        if not _u32.SetClipboardData(CF_DIB, hmem):
            _k32.GlobalFree(hmem)
            raise OSError("SetClipboardData(CF_DIB) failed")
    finally:
        _u32.CloseClipboard()


@dataclass(frozen=True)
class PowerStateSnapshot:
    source: str  # "powercfg" | "nt_power_info"
    display_required: bool
    system_required: bool
    raw_text: str


def query_power_state() -> PowerStateSnapshot:
    """Query OS Keep Awake / execution state via powercfg or CallNtPowerInformation."""
    proc = subprocess.run(
        ["powercfg", "/requests"],
        capture_output=True,
        text=True,
        timeout=5.0,
    )
    if proc.returncode == 0:
        out = proc.stdout
        has_dn = "dynamic-notch" in out.lower()
        return PowerStateSnapshot(
            source="powercfg",
            display_required=has_dn and "DISPLAY:" in out,
            system_required=has_dn and "SYSTEM:" in out,
            raw_text=out,
        )

    state = wintypes.ULONG(0)
    status = _powrprof.CallNtPowerInformation(16, None, 0, ctypes.byref(state), ctypes.sizeof(state))
    if status != 0:
        raise unittest.SkipTest(f"Neither powercfg (elevated) nor CallNtPowerInformation available (status={status})")
    val = int(state.value)
    return PowerStateSnapshot(
        source="nt_power_info",
        display_required=bool(val & ES_DISPLAY_REQUIRED),
        system_required=bool(val & ES_SYSTEM_REQUIRED),
        raw_text=f"SystemExecutionState=0x{val:x}",
    )


class AudioEndpointOracle:
    """Pure ctypes COM wrapper for IMMDeviceEnumerator -> IAudioEndpointVolume."""

    _CLSID_ENUM = _GUID.from_str("{BCDE0395-E52F-467C-8E3D-C4579291692E}")
    _IID_ENUM = _GUID.from_str("{A95664D2-9614-4F35-A746-DE8DB63617E6}")
    _IID_VOL = _GUID.from_str("{5CDF2C82-841E-4546-9722-0CF74078229A}")

    @staticmethod
    def _vcall(ptr: ctypes.c_void_p, idx: int, restype: Any, *argtypes: Any) -> Any:
        vtbl = ctypes.cast(ptr, ctypes.POINTER(ctypes.POINTER(ctypes.c_void_p))).contents
        return ctypes.WINFUNCTYPE(restype, ctypes.c_void_p, *argtypes)(vtbl[idx])

    @classmethod
    def _with_volume(cls, flow: int, fn: Callable[[ctypes.c_void_p], Any]) -> Any:
        # flow: 0 = eRender, 1 = eCapture; role: 0 = eConsole
        _ole32.CoInitializeEx(None, 2)
        p_enum = ctypes.c_void_p()
        p_dev = ctypes.c_void_p()
        p_vol = ctypes.c_void_p()
        try:
            hr = _ole32.CoCreateInstance(
                ctypes.byref(cls._CLSID_ENUM),
                None,
                23,
                ctypes.byref(cls._IID_ENUM),
                ctypes.byref(p_enum),
            )
            if hr != 0 or not p_enum:
                raise unittest.SkipTest(f"MMDeviceEnumerator unavailable (hr=0x{hr & 0xFFFFFFFF:x})")
            hr = cls._vcall(
                p_enum,
                4,
                ctypes.c_long,
                ctypes.c_int,
                ctypes.c_int,
                ctypes.POINTER(ctypes.c_void_p),
            )(p_enum, flow, 0, ctypes.byref(p_dev))
            if hr != 0 or not p_dev:
                raise unittest.SkipTest(f"No default audio endpoint for flow={flow} (hr=0x{hr & 0xFFFFFFFF:x})")
            hr = cls._vcall(
                p_dev,
                3,
                ctypes.c_long,
                ctypes.POINTER(_GUID),
                ctypes.c_uint32,
                ctypes.c_void_p,
                ctypes.POINTER(ctypes.c_void_p),
            )(p_dev, ctypes.byref(cls._IID_VOL), 23, None, ctypes.byref(p_vol))
            if hr != 0 or not p_vol:
                raise unittest.SkipTest(f"IAudioEndpointVolume unavailable (hr=0x{hr & 0xFFFFFFFF:x})")
            return fn(p_vol)
        finally:
            for ptr in (p_vol, p_dev, p_enum):
                if ptr:
                    cls._vcall(ptr, 2, ctypes.c_ulong)(ptr)

    @classmethod
    def get_mute(cls, capture: bool = False) -> bool:
        flow = 1 if capture else 0

        def _get(p_vol: ctypes.c_void_p) -> bool:
            mute = wintypes.BOOL()
            hr = cls._vcall(p_vol, 15, ctypes.c_long, ctypes.POINTER(wintypes.BOOL))(p_vol, ctypes.byref(mute))
            if hr != 0:
                raise OSError(f"IAudioEndpointVolume::GetMute failed (hr=0x{hr & 0xFFFFFFFF:x})")
            return bool(mute.value)

        return bool(cls._with_volume(flow, _get))

    @classmethod
    def set_mute(cls, muted: bool, capture: bool = False) -> None:
        flow = 1 if capture else 0

        def _set(p_vol: ctypes.c_void_p) -> None:
            hr = cls._vcall(
                p_vol,
                14,
                ctypes.c_long,
                wintypes.BOOL,
                ctypes.c_void_p,
            )(p_vol, wintypes.BOOL(1 if muted else 0), None)
            if hr < 0:
                raise OSError(f"IAudioEndpointVolume::SetMute failed (hr=0x{hr & 0xFFFFFFFF:x})")

        cls._with_volume(flow, _set)


def read_autostart_reg_value() -> str | None:
    try:
        with winreg.OpenKey(
            winreg.HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\Run",
            0,
            winreg.KEY_READ,
        ) as k:
            val, _ = winreg.QueryValueEx(k, "DynamicNotch")
            return str(val)
    except FileNotFoundError:
        return None


def restore_autostart_reg_value(previous: str | None) -> None:
    with winreg.OpenKey(
        winreg.HKEY_CURRENT_USER,
        r"Software\Microsoft\Windows\CurrentVersion\Run",
        0,
        winreg.KEY_SET_VALUE,
    ) as k:
        if previous is None:
            try:
                winreg.DeleteValue(k, "DynamicNotch")
            except FileNotFoundError:
                pass
        else:
            winreg.SetValueEx(k, "DynamicNotch", 0, winreg.REG_SZ, previous)


# ---------------------------------------------------------------------------
# Local ThreadingHTTPServer Mocks (127.0.0.1:0)
# ---------------------------------------------------------------------------


@dataclass
class CapturedHTTPRequest:
    method: str
    path: str
    query: dict[str, list[str]]
    headers: dict[str, str]
    raw_body: bytes
    json_body: Any = None


class _LocalMockServerBase:
    def __init__(self) -> None:
        self.requests: list[CapturedHTTPRequest] = []
        self.lock = threading.Lock()
        self.stop_event = threading.Event()
        self._srv: http.server.ThreadingHTTPServer | None = None
        self._thread: threading.Thread | None = None

    @property
    def port(self) -> int:
        assert self._srv is not None
        return int(self._srv.server_port)

    @property
    def base_url(self) -> str:
        return f"http://127.0.0.1:{self.port}"

    def start(self) -> "_LocalMockServerBase":
        raise NotImplementedError

    def close(self) -> None:
        self.stop_event.set()
        if self._srv is not None:
            self._srv.shutdown()
            self._srv.server_close()
            self._srv = None
        if self._thread is not None:
            self._thread.join(timeout=2.0)
            self._thread = None

    def __enter__(self) -> Any:
        return self.start()

    def __exit__(self, *_: Any) -> None:
        self.close()


class MockAIServer(_LocalMockServerBase):
    """Mocks OpenRouter, local OpenAI/Ollama, and direct Gemini HTTP endpoints."""

    def __init__(self, chunks: list[str] | None = None) -> None:
        super().__init__()
        self.chunks = chunks or ["Mock ", "AI ", "reply."]
        self.queued_responses: list[tuple[int, dict[str, str], bytes]] = []
        self.malformed_sse_prefix: bool = False
        self.hang_seconds: float = 0.0

    def queue_error(self, status: int, body: bytes = b'{"error":"mock"}') -> None:
        with self.lock:
            self.queued_responses.append((status, {"Content-Type": "application/json"}, body))

    def start(self) -> "MockAIServer":
        outer = self

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, fmt: str, *args: Any) -> None:
                return

            def do_POST(self) -> None:
                length = int(self.headers.get("Content-Length", "0") or 0)
                raw = self.rfile.read(length) if length > 0 else b""
                try:
                    parsed_json = json.loads(raw.decode("utf-8")) if raw else None
                except Exception:
                    parsed_json = None

                split = urllib.parse.urlsplit(self.path)
                req = CapturedHTTPRequest(
                    method="POST",
                    path=split.path,
                    query=urllib.parse.parse_qs(split.query),
                    headers={k.lower(): v for k, v in self.headers.items()},
                    raw_body=raw,
                    json_body=parsed_json,
                )

                queued = None
                with outer.lock:
                    outer.requests.append(req)
                    if outer.queued_responses:
                        queued = outer.queued_responses.pop(0)
                    chunks = list(outer.chunks)
                    malformed = outer.malformed_sse_prefix
                    hang_sec = outer.hang_seconds

                if queued is not None:
                    status, hdrs, body = queued
                    self.send_response(status)
                    for hk, hv in hdrs.items():
                        self.send_header(hk, hv)
                    self.send_header("Content-Length", str(len(body)))
                    self.end_headers()
                    self.wfile.write(body)
                    self.wfile.flush()
                    return

                is_gemini = "generateContent" in split.path
                if is_gemini and "streamGenerateContent" not in split.path:
                    body = contracts.gemini_json_body("".join(chunks))
                    self.send_response(200)
                    self.send_header("Content-Type", "application/json")
                    self.send_header("Content-Length", str(len(body)))
                    self.end_headers()
                    self.wfile.write(body)
                    self.wfile.flush()
                    return

                if is_gemini:
                    body = contracts.gemini_sse_body(chunks)
                else:
                    body = contracts.openrouter_sse_body(chunks)

                if malformed:
                    body = b"data: {broken_json\n\n" + body

                if hang_sec > 0:
                    self.send_response(200)
                    self.send_header("Content-Type", "text/event-stream")
                    self.send_header("Cache-Control", "no-cache")
                    self.end_headers()
                    first = b'data: {"choices":[{"delta":{"content":"partial "}}]}\n\n'
                    self.wfile.write(first)
                    self.wfile.flush()
                    outer.stop_event.wait(hang_sec)
                    return

                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
                self.wfile.flush()

        self._srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self._thread = threading.Thread(target=self._srv.serve_forever, daemon=True)
        self._thread.start()
        return self


class MockWeatherServer(_LocalMockServerBase):
    """Mocks Open-Meteo /v1/forecast endpoint."""

    def __init__(self, temperature_2m: float = 22.4, weather_code: int = 1) -> None:
        super().__init__()
        self.temperature_2m = temperature_2m
        self.weather_code = weather_code
        self.queued_responses: list[tuple[int, bytes]] = []

    def queue_response(self, status: int, body: bytes) -> None:
        with self.lock:
            self.queued_responses.append((status, body))

    def start(self) -> "MockWeatherServer":
        outer = self

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, fmt: str, *args: Any) -> None:
                return

            def do_GET(self) -> None:
                split = urllib.parse.urlsplit(self.path)
                req = CapturedHTTPRequest(
                    method="GET",
                    path=split.path,
                    query=urllib.parse.parse_qs(split.query),
                    headers={k.lower(): v for k, v in self.headers.items()},
                    raw_body=b"",
                    json_body=None,
                )
                queued = None
                with outer.lock:
                    outer.requests.append(req)
                    if outer.queued_responses:
                        queued = outer.queued_responses.pop(0)
                    temp = outer.temperature_2m
                    code = outer.weather_code

                if queued is not None:
                    status, body = queued
                else:
                    status = 200
                    body = contracts.open_meteo_json_body(temp, code)

                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
                self.wfile.flush()

        self._srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self._thread = threading.Thread(target=self._srv.serve_forever, daemon=True)
        self._thread.start()
        return self


class MockTransferServer(_LocalMockServerBase):
    """Serves deterministic streaming byte payloads for network throughput tests."""

    def __init__(self, payload_bytes: int = 4 * 1024 * 1024) -> None:
        super().__init__()
        self.payload_bytes = payload_bytes

    def start(self) -> "MockTransferServer":
        outer = self

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, fmt: str, *args: Any) -> None:
                return

            def do_GET(self) -> None:
                split = urllib.parse.urlsplit(self.path)
                with outer.lock:
                    outer.requests.append(
                        CapturedHTTPRequest(
                            method="GET",
                            path=split.path,
                            query=urllib.parse.parse_qs(split.query),
                            headers={k.lower(): v for k, v in self.headers.items()},
                            raw_body=b"",
                        )
                    )
                self.send_response(200)
                self.send_header("Content-Type", "application/octet-stream")
                self.send_header("Content-Length", str(outer.payload_bytes))
                self.end_headers()
                chunk = b"X" * 65536
                remaining = outer.payload_bytes
                while remaining > 0 and not outer.stop_event.is_set():
                    n = min(remaining, len(chunk))
                    self.wfile.write(chunk[:n])
                    remaining -= n
                self.wfile.flush()

        self._srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self._thread = threading.Thread(target=self._srv.serve_forever, daemon=True)
        self._thread.start()
        return self


def find_unused_local_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


def test_meta(
    test_id: str,
    feature: str,
    tier: int,
    wave: str,
    title: str,
    interactive: bool = False,
) -> Callable[[Callable[..., Any]], Callable[..., Any]]:
    """Attach structured metadata to a unittest method for --list and filtering."""

    def decorator(fn: Callable[..., Any]) -> Callable[..., Any]:
        fn._e2e_meta = {  # type: ignore[attr-defined]
            "id": test_id,
            "feature": feature,
            "tier": tier,
            "wave": wave,
            "title": title,
            "interactive": interactive,
        }
        return fn

    return decorator
