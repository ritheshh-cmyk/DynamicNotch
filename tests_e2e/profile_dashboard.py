"""Exercise repeated page changes in an isolated profile. Requires psutil."""

import argparse
import json
import time

import psutil

import harness


def profile(cycles, delay, lightweight):
    with harness.NotchInstance(config_overrides={
        "general": {"lightweight": lightweight},
        "modules": {"weather": False, "notifications": False, "clipboard": False},
    }) as inst:
        inst.start(["pin", "settings"])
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
            for page in ("home", "timer", "network", "all", "settings"):
                if inst.send_ipc(["expand", page]) != 1:
                    raise RuntimeError(f"Failed to open {page}")
                time.sleep(delay)
            if (i+1) % 5 == 0 or i+1 == cycles:
                sample(f"cycle {i+1}")
                inst.assert_no_panics()
        idle("after cycles")
        inst.send_ipc(["collapse"])
        idle("collapsed")
        inst.assert_no_panics()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--cycles", type=int, default=20)
    parser.add_argument("--delay", type=float, default=0.6)
    parser.add_argument("--lightweight", action="store_true")
    args = parser.parse_args()
    profile(args.cycles, args.delay, args.lightweight)
