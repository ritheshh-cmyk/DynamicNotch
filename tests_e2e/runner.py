"""CLI runner, wave capability detector, and self-check for DynamicNotch E2E tests."""

from __future__ import annotations

import argparse
import json
import sys
import time
import unittest
import urllib.request
from collections import Counter
from pathlib import Path
from typing import Any

# Ensure tests_e2e/ is importable regardless of caller CWD
_THIS_DIR = Path(__file__).resolve().parent
if str(_THIS_DIR) not in sys.path:
    sys.path.insert(0, str(_THIS_DIR))

import contracts  # noqa: E402
import harness  # noqa: E402

TIER_MODULES = {
    1: "test_tier1_features",
    2: "test_tier2_boundaries",
    3: "test_tier3_combinations",
    4: "test_tier4_scenarios",
}


def _iter_tests(suite: unittest.TestSuite):
    for item in suite:
        if isinstance(item, unittest.TestSuite):
            yield from _iter_tests(item)
        else:
            yield item


def _get_test_meta(test: unittest.TestCase) -> dict[str, Any]:
    method_name = getattr(test, "_testMethodName", "")
    method = getattr(test, method_name, None)
    meta = getattr(method, "_e2e_meta", None)
    if meta:
        return dict(meta)
    return {
        "id": method_name,
        "feature": "F0",
        "tier": 0,
        "wave": "core",
        "title": method_name,
        "interactive": False,
    }


def load_filtered_suite(
    tiers: set[int] | None = None,
    features: set[str] | None = None,
) -> tuple[unittest.TestSuite, list[tuple[unittest.TestCase, dict[str, Any]]]]:
    loader = unittest.TestLoader()
    selected_tiers = sorted(tiers) if tiers else [1, 2, 3, 4]
    master = unittest.TestSuite()
    items: list[tuple[unittest.TestCase, dict[str, Any]]] = []

    for tier_num in selected_tiers:
        mod_name = TIER_MODULES[tier_num]
        mod = __import__(mod_name)
        mod_suite = loader.loadTestsFromModule(mod)
        for tc in _iter_tests(mod_suite):
            meta = _get_test_meta(tc)
            if features:
                tc_features = {f.strip().upper() for f in str(meta["feature"]).split(",")}
                if not (tc_features & features):
                    continue
            master.addTest(tc)
            items.append((tc, meta))
    return master, items


def _parse_tiers(raw: list[str] | None) -> set[int] | None:
    if not raw:
        return None
    out: set[int] = set()
    for token in raw:
        for part in token.split(","):
            p = part.strip().lower()
            if p == "all":
                return {1, 2, 3, 4}
            if p in {"1", "2", "3", "4"}:
                out.add(int(p))
            else:
                raise argparse.ArgumentTypeError(f"Invalid --tier value: {part!r}")
    return out


def _parse_features(raw: list[str] | None) -> set[str] | None:
    if not raw:
        return None
    out: set[str] = set()
    for token in raw:
        for part in token.split(","):
            f = part.strip().upper()
            if f not in contracts.FEATURES:
                raise argparse.ArgumentTypeError(f"Unknown feature {f!r}; valid: {sorted(contracts.FEATURES)}")
            out.add(f)
    return out


def _parse_waves(raw: str) -> set[str]:
    waves: set[str] = set()
    for part in raw.split(","):
        w = part.strip()
        if w in contracts.ALL_WAVES:
            waves.add(w)
        elif w.upper() in {"A", "B", "C"}:
            waves.add(w.upper())
        elif w.lower() == "core":
            waves.add("core")
        elif w:
            raise argparse.ArgumentTypeError(f"Unknown wave {w!r}; expected core,A,B,C")
    return waves


def run_self_check() -> int:
    print("== DynamicNotch E2E Self-Check ==")
    failures: list[str] = []

    # 1. Contracts & Feature registry
    if len(contracts.FEATURES) != 10:
        failures.append(f"Expected 10 features F0..F9, got {len(contracts.FEATURES)}")
    print(f"[OK] Contracts loaded: {len(contracts.FEATURES)} features ({', '.join(sorted(contracts.FEATURES))})")

    # 2. Win32 Job Object & Mutex Probe
    try:
        with harness.Win32JobObject():
            pass
        print("[OK] Win32JobObject create/set-limit/close succeeded")
    except Exception as exc:
        failures.append(f"Win32JobObject failed: {exc}")

    live = harness.probe_live_instance()
    print(
        f"[OK] Win32 Pre-flight Guard probe: busy={live.busy}, "
        f"mutex_err={live.mutex_last_error}, hwnd={live.hwnd}"
    )

    # 3. Binary resolution & wave probing (non-disruptive)
    try:
        binfo = harness.resolve_binary()
        detected = contracts.detect_waves_from_binary_bytes(binfo.path)
        print(f"[OK] Binary resolved: {binfo.path} ({binfo.source}), static waves={sorted(detected)}")
    except FileNotFoundError as exc:
        print(f"[WARN] Binary not resolved with current flags ({exc}); checking prebuilt availability")
        if contracts.PREBUILT_EXE.is_file():
            detected = contracts.detect_waves_from_binary_bytes(contracts.PREBUILT_EXE)
            print(f"[OK] Prebuilt binary exists: {contracts.PREBUILT_EXE}, static waves={sorted(detected)}")
        else:
            failures.append("No dynamic-notch.exe binary found anywhere (not even prebuilt)")

    # 4. Local ThreadingHTTPServer mocks (127.0.0.1:0, ProxyHandler({}))
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    try:
        with harness.MockAIServer(["Hello", " world"]) as ai_srv:
            req = urllib.request.Request(
                f"{ai_srv.base_url}/v1/chat/completions",
                data=b'{"model":"m","messages":[]}',
                headers={"Content-Type": "application/json", "Authorization": "Bearer sk-selfcheck"},
                method="POST",
            )
            with opener.open(req, timeout=3.0) as resp:
                body = resp.read().decode("utf-8")
                assert resp.status == 200 and "Hello" in body and "[DONE]" in body
                assert len(ai_srv.requests) == 1
                assert ai_srv.requests[0].headers.get("authorization") == "Bearer sk-selfcheck"
        print("[OK] MockAIServer 127.0.0.1:0 SSE roundtrip & capture verified")
    except Exception as exc:
        failures.append(f"MockAIServer self-check failed: {exc}")

    try:
        with harness.MockWeatherServer(temperature_2m=19.5, weather_code=2) as w_srv:
            with opener.open(f"{w_srv.base_url}/v1/forecast?latitude=52.52&longitude=13.41", timeout=3.0) as resp:
                data = json.loads(resp.read().decode("utf-8"))
                assert resp.status == 200 and data["current"]["temperature_2m"] == 19.5
                assert len(w_srv.requests) == 1
        print("[OK] MockWeatherServer 127.0.0.1:0 Open-Meteo roundtrip & capture verified")
    except Exception as exc:
        failures.append(f"MockWeatherServer self-check failed: {exc}")

    # 5. Suite inventory count check
    try:
        _, items = load_filtered_suite()
        tier_counts = Counter(meta["tier"] for _, meta in items)
        feature_t1 = Counter(meta["feature"] for _, meta in items if meta["tier"] == 1)
        feature_t2 = Counter(meta["feature"] for _, meta in items if meta["tier"] == 2)
        ids = [meta["id"] for _, meta in items]
        assert len(ids) == len(set(ids)), "Duplicate test IDs detected"
        assert tier_counts[1] == 50, f"Tier 1 expected 50, got {tier_counts[1]}"
        assert tier_counts[2] == 50, f"Tier 2 expected 50, got {tier_counts[2]}"
        assert tier_counts[3] == 12, f"Tier 3 expected 12, got {tier_counts[3]}"
        assert tier_counts[4] == 8, f"Tier 4 expected 8, got {tier_counts[4]}"
        for fid in contracts.FEATURES:
            assert feature_t1[fid] == 5, f"{fid} Tier 1 expected 5, got {feature_t1[fid]}"
            assert feature_t2[fid] == 5, f"{fid} Tier 2 expected 5, got {feature_t2[fid]}"
        print(
            f"[OK] Suite inventory verified: total={len(items)} "
            f"(T1={tier_counts[1]}, T2={tier_counts[2]}, T3={tier_counts[3]}, T4={tier_counts[4]})"
        )
    except Exception as exc:
        failures.append(f"Suite inventory verification failed: {exc}")

    if failures:
        print("\nSelf-check FAILED:")
        for f in failures:
            print(f"  - {f}")
        return 1
    print("\nSelf-check PASSED.")
    return 0


class _JsonTrackingResult(unittest.TextTestResult):
    def __init__(self, stream: Any, descriptions: bool, verbosity: int) -> None:
        super().__init__(stream, descriptions, verbosity)
        self.records: list[dict[str, Any]] = []
        self._starts: dict[unittest.TestCase, float] = {}

    def startTest(self, test: unittest.TestCase) -> None:
        self._starts[test] = time.monotonic()
        super().startTest(test)

    def _record(self, test: unittest.TestCase, status: str, detail: str = "") -> None:
        meta = _get_test_meta(test)
        dur = time.monotonic() - self._starts.get(test, time.monotonic())
        self.records.append(
            {
                "id": meta["id"],
                "feature": meta["feature"],
                "tier": meta["tier"],
                "wave": meta["wave"],
                "title": meta["title"],
                "interactive": meta["interactive"],
                "status": status,
                "duration_s": round(dur, 4),
                "detail": detail,
            }
        )

    def addSuccess(self, test: unittest.TestCase) -> None:
        super().addSuccess(test)
        self._record(test, "PASS")

    def addSkip(self, test: unittest.TestCase, reason: str) -> None:
        super().addSkip(test, reason)
        self._record(test, "SKIP", reason)

    def addFailure(self, test: unittest.TestCase, err: Any) -> None:
        super().addFailure(test, err)
        self._record(test, "FAIL", self._exc_info_to_string(err, test))

    def addError(self, test: unittest.TestCase, err: Any) -> None:
        super().addError(test, err)
        self._record(test, "ERROR", self._exc_info_to_string(err, test))


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="DynamicNotch Opaque-Box E2E Test Runner")
    parser.add_argument("--tier", action="append", help="Tier(s) to run: 1, 2, 3, 4, or all")
    parser.add_argument("--feature", action="append", help="Feature filter: F0..F9")
    parser.add_argument("--waves", default="auto", help="Wave filter: auto or comma-separated core,A,B,C")
    parser.add_argument("--require-waves", default="", help="Fail if any specified wave is missing (e.g. core,A,B,C)")
    parser.add_argument("--exe", default=None, help="Explicit path to dynamic-notch.exe")
    parser.add_argument("--allow-prebuilt", action="store_true", help="Allow target/prebuilt fallback binary")
    parser.add_argument("--require-live", action="store_true", help="Fail instead of skipping if live desktop holds mutex")
    parser.add_argument("--include-interactive", action="store_true", help="Run @interactive_only desktop tests")
    parser.add_argument("--list", action="store_true", help="List all matching tests without running")
    parser.add_argument("--self-check", action="store_true", help="Run harness & contract self-check")
    parser.add_argument("--json-out", default=None, help="Write structured JSON test report to path")
    parser.add_argument("-v", "--verbose", action="store_true", help="Verbose unittest output")
    args = parser.parse_args(argv)

    harness.configure_runtime(
        exe_override=args.exe,
        allow_prebuilt=args.allow_prebuilt,
        require_live=args.require_live,
        include_interactive=args.include_interactive,
        enabled_waves=None if args.waves.lower() == "auto" else _parse_waves(args.waves),
        required_waves=_parse_waves(args.require_waves) if args.require_waves else set(),
    )

    if args.self_check:
        return run_self_check()

    tiers = _parse_tiers(args.tier)
    features = _parse_features(args.feature)
    suite, items = load_filtered_suite(tiers=tiers, features=features)

    if args.list:
        for _, meta in items:
            tag = " [interactive]" if meta["interactive"] else ""
            print(
                f"{meta['id']:10s} | T{meta['tier']} | {meta['feature']:12s} | "
                f"wave={meta['wave']:4s} | {meta['title']}{tag}"
            )
        print(f"\nTotal listed: {len(items)} tests")
        return 0

    try:
        binfo = harness.resolve_binary()
    except FileNotFoundError as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 2

    active_waves = harness.get_active_waves()
    missing_req = sorted(harness._RUNTIME.required_waves - active_waves)
    live_status = harness.probe_live_instance()
    print(
        f"DynamicNotch E2E | exe={binfo.path} ({binfo.source}) | "
        f"waves={sorted(active_waves)} | live_mutex_busy={live_status.busy} | tests={len(items)}"
    )
    if missing_req:
        print(f"ERROR: Required waves missing from binary: {missing_req}", file=sys.stderr)

    runner = unittest.TextTestRunner(
        verbosity=2 if args.verbose else 1,
        resultclass=_JsonTrackingResult,
    )
    result: _JsonTrackingResult = runner.run(suite)  # type: ignore[assignment]

    counts = Counter(r["status"] for r in result.records)
    print(
        f"\nSummary: total={len(result.records)} pass={counts['PASS']} "
        f"skip={counts['SKIP']} fail={counts['FAIL']} error={counts['ERROR']}"
    )

    if args.json_out:
        out_path = Path(args.json_out)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        payload = {
            "binary": str(binfo.path),
            "binary_source": binfo.source,
            "detected_waves": sorted(active_waves),
            "live_mutex_busy": live_status.busy,
            "counts": dict(counts),
            "tests": result.records,
        }
        out_path.write_text(json.dumps(payload, indent=2), encoding="utf-8")

    return 0 if (result.wasSuccessful() and not missing_req) else 1


if __name__ == "__main__":
    sys.exit(main())
