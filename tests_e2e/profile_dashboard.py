"""Exercise repeated page changes in an isolated profile. Requires psutil."""

import argparse
import json
import time

import psutil

import harness


def profile(cycles, delay, lightweight, ultra_light=False, settle=0):
    with harness.NotchInstance(stage_exe=True, config_overrides={
        "general": {"lightweight": lightweight, "ultra_light": ultra_light},
        "modules": {"weather": False, "notifications": False, "clipboard": False},
    }) as inst:
        boot = time.monotonic()
        inst.start(["pin", "settings"])
        print(json.dumps(dict(stage="startup", ready_ms=round((time.monotonic()-boot)*1000))), flush=True)
        proc = psutil.Process(inst.proc.pid)
        started = time.monotonic()

        def sample(stage):
            mem = proc.memory_info()
            record = dict(stage=stage, seconds=round(time.monotonic() - started, 1),
                          rss_mib=round(mem.rss / 2**20, 1), private_mib=round(mem.private / 2**20, 1),
                          threads=proc.num_threads(), handles=proc.num_handles())
            print(json.dumps(record), flush=True)

        def idle(stage):
            time.sleep(5)
            print(json.dumps(dict(stage=stage, cpu_percent=proc.cpu_percent(interval=5))), flush=True)
            sample(stage)

        idle("pinned")
        for i in range(cycles):
            for page in ("home", "timer", "notes" if ultra_light else "network", "all", "settings"):
                if inst.send_ipc(["expand", page]) != 1:
                    raise RuntimeError(f"Failed to open {page}")
                time.sleep(delay)
            if (i+1) % 5 == 0 or i+1 == cycles:
                sample(f"cycle {i+1}")
                inst.assert_no_panics()
        idle("after cycles")
        if inst.send_ipc(["collapse"]) != 1:
            raise RuntimeError("Failed to collapse the notch")
        idle("collapsed")
        if settle:
            time.sleep(settle)
            sample("settled")
        inst.assert_no_panics()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--cycles", type=int, default=20)
    parser.add_argument("--delay", type=float, default=0.6)
    parser.add_argument("--lightweight", action="store_true")
    parser.add_argument("--ultra-light", action="store_true")
    parser.add_argument("--settle", type=float, default=0,
                        help="Sample again after this many extra seconds of idle time")
    args = parser.parse_args()
    if args.settle < 0:
        parser.error("--settle must be non-negative")
    profile(args.cycles, args.delay, args.lightweight, args.ultra_light, args.settle)
