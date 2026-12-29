#!/usr/bin/env python3
"""Cross-platform 500-file median-of-5 benchmark for sloptrap."""

import json
import os
import platform
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path


def run(cmd, cwd=None, stdin_text=None, env=None, check=True):
    return subprocess.run(
        cmd,
        cwd=cwd,
        input=stdin_text,
        env=env,
        text=True,
        capture_output=True,
        check=check,
    )


def median_runs(fn, warmup=1, runs=5):
    for i in range(warmup):
        fn(f"warmup-{i}")
    wall = []
    internal = []
    for i in range(runs):
        t0 = time.perf_counter()
        int_ms = fn(f"run-{i}")
        wall.append((time.perf_counter() - t0) * 1000.0)
        if int_ms is not None:
            internal.append(int_ms)
    return statistics.median(wall), (statistics.median(internal) if internal else None)


def seed_repo(repo: Path):
    src = repo / "src"
    src.mkdir(parents=True, exist_ok=True)
    run(["git", "init", "-q"], cwd=repo)
    run(["git", "config", "user.name", "Bench"], cwd=repo)
    run(["git", "config", "user.email", "bench@example.com"], cwd=repo)
    run(["git", "config", "core.autocrlf", "false"], cwd=repo)

    for i in range(1, 126):
        (src / f"mod_{i}.ts").write_text(
            f"export function procTs{i}(xs: number[], k: number): number[] {{ "
            f"const out: number[] = []; for (let i = 0; i < xs.length; i++) {{ "
            f"const v = xs[i] * k + {i}; if (v > 100) {{ out.push(100); }} "
            f"else {{ out.push(Math.round(v)); }} }} return out; }}\n",
            encoding="utf-8",
        )
        (src / f"mod_{i}.py").write_text(
            f"def proc_py_{i}(xs, k):\n    out = []\n    for x in xs:\n"
            f"        v = x * k + {i}\n        if v > 100:\n            out.append(100)\n"
            f"        else:\n            out.append(round(v))\n    return out\n",
            encoding="utf-8",
        )
        (src / f"mod_{i}.rs").write_text(
            f"pub fn proc_rs_{i}(xs: &[i32], k: i32) -> Vec<i32> {{ "
            f"let mut out = Vec::new(); for x in xs {{ let v = x * k + {i}; "
            f"if v > 100 {{ out.push(100); }} else {{ out.push(v); }} }} out }}\n",
            encoding="utf-8",
        )
        (src / f"mod_{i}.go").write_text(
            f"package main\nfunc procGo{i}(xs []int, k int) []int {{ "
            f"out := []int{{}}; for _, x := range xs {{ v := x*k + {i}; "
            f"if v > 100 {{ out = append(out, 100) }} else {{ out = append(out, v) }} }}; "
            f"return out }}\n",
            encoding="utf-8",
        )

    run(["git", "add", "."], cwd=repo)
    run(["git", "commit", "-q", "-m", "seed 500 prod files"], cwd=repo)

    for c in range(1, 30):
        if c in (5, 12, 18, 24):
            (src / f"hist_{c}.ts").write_text(
                f"export function h{c}() {{ try {{ run(); }} catch {{}} debugger; }}\n",
                encoding="utf-8",
            )
            msg = f"fix: sloppy patch {c}"
        else:
            p = src / f"mod_{c}.ts"
            p.write_text(p.read_text(encoding="utf-8") + f"export const r{c} = {c};\n", encoding="utf-8")
            msg = f"feat: update mod {c}"
        run(["git", "add", "."], cwd=repo)
        run(["git", "commit", "-q", "-m", msg], cwd=repo)


def main():
    if len(sys.argv) < 2:
        print("usage: bench_500.py <path-to-sloptrap-bin>", file=sys.stderr)
        sys.exit(2)
    bin_path = str(Path(sys.argv[1]).resolve())
    size_mb = Path(bin_path).stat().st_size / (1024 * 1024)

    tmp_root = Path(tempfile.mkdtemp(prefix="sloptrap-b500-"))
    repo = tmp_root / "repo"
    cache = tmp_root / "cache"
    repo.mkdir()
    cache.mkdir()
    env = os.environ.copy()
    env["SLOPTRAP_CACHE_DIR"] = str(cache)

    try:
        seed_repo(repo)
        src = repo / "src"

        # 1. hook start (clean 500-file tree)
        def bench_start(tag):
            payload = json.dumps({"session_id": f"start-{tag}", "cwd": str(repo)})
            run([bin_path, "hook", "claude", "--event", "start"], stdin_text=payload, env=env)
            return None

        start_med, _ = median_runs(bench_start)

        # Save clean snapshot file to reuse cleanly for stop benchmarks
        state_files = list((cache / "state").rglob("start-run-0.json"))
        clean_state_bytes = state_files[0].read_bytes()
        state_dir = state_files[0].parent

        def seed_clean_session(sid):
            (state_dir / f"{sid}.json").write_bytes(clean_state_bytes)

        # 2. hook stop (5 changed non-test TS/Py/Go files -> skips cat-file --batch!)
        (src / "dup_new.ts").write_text(
            "export function dupFn(vals: number[], scale: number): number[] { "
            "const res: number[] = []; for (let j = 0; j < vals.length; j++) { "
            "const w = vals[j] * scale + 1; if (w > 100) { res.push(100); } "
            "else { res.push(Math.round(w)); } } return res; }\n",
            encoding="utf-8",
        )
        for name, extra in [
            ("mod_1.ts", "\ntry { ping(); } catch {}\n"),
            ("mod_2.ts", "\ndebugger;\n"),
            ("mod_3.py", "\nbreakpoint()\n"),
            ("mod_4.go", '\nfunc bad() { panic("not implemented") }\n'),
        ]:
            p = src / name
            p.write_text(p.read_text(encoding="utf-8") + extra, encoding="utf-8")

        def bench_stop_no_batch(tag):
            sid = f"stopnb-{tag}"
            seed_clean_session(sid)
            payload = json.dumps({"session_id": sid, "cwd": str(repo)})
            run([bin_path, "hook", "claude", "--event", "stop"], stdin_text=payload, env=env, check=False)
            return None

        stop_nb_med, _ = median_runs(bench_stop_no_batch)

        # 3. hook stop (5 changed files including Rust -> triggers selective cat-file --batch)
        p_rs = src / "mod_3.rs"
        p_rs.write_text(p_rs.read_text(encoding="utf-8") + "\npub fn stub() { todo!(); }\n", encoding="utf-8")

        def bench_stop_with_batch(tag):
            sid = f"stopwb-{tag}"
            seed_clean_session(sid)
            payload = json.dumps({"session_id": sid, "cwd": str(repo)})
            run([bin_path, "hook", "claude", "--event", "stop"], stdin_text=payload, env=env, check=False)
            return None

        stop_wb_med, _ = median_runs(bench_stop_with_batch)

        # 4. check (cold SL040 cache)
        def bench_check_cold(_tag):
            shutil.rmtree(cache / "dup_index", ignore_errors=True)
            res = run([bin_path, "check", "--path", str(repo), "--format", "json"], env=env, check=False)
            return float(json.loads(res.stdout)["elapsed_ms"])

        cold_wall, cold_int = median_runs(bench_check_cold)

        # 5. check (warm SL040 cache)
        def bench_check_warm(_tag):
            res = run([bin_path, "check", "--path", str(repo), "--format", "json"], env=env, check=False)
            return float(json.loads(res.stdout)["elapsed_ms"])

        warm_wall, warm_int = median_runs(bench_check_warm)

        # 6. audit --commits 30
        def bench_audit(_tag):
            res = run([bin_path, "audit", "--commits", "30", "--path", str(repo), "--format", "json"], env=env)
            return float(json.loads(res.stdout)["elapsed_ms"])

        audit_wall, audit_int = median_runs(bench_audit)

        print(f"=== sloptrap 500-file benchmark ({platform.system()} {platform.machine()}, bin={size_mb:.2f} MB) ===")
        print(f"{'Scenario':<38} | {'Wall median':>11} | {'Internal median':>15}")
        print("-" * 72)
        print(f"{'hook start (clean 500f)':<38} | {start_med:>8.1f} ms | {'-':>15}")
        print(f"{'hook stop (5f TS/Py/Go, no batch)':<38} | {stop_nb_med:>8.1f} ms | {'-':>15}")
        print(f"{'hook stop (incl. Rust, cat-file)':<38} | {stop_wb_med:>8.1f} ms | {'-':>15}")
        print(f"{'check (cold SL040 cache)':<38} | {cold_wall:>8.1f} ms | {cold_int:>12.1f} ms")
        print(f"{'check (warm SL040 cache)':<38} | {warm_wall:>8.1f} ms | {warm_int:>12.1f} ms")
        print(f"{'audit --commits 30':<38} | {audit_wall:>8.1f} ms | {audit_int:>12.1f} ms")
    finally:
        shutil.rmtree(tmp_root, ignore_errors=True)


if __name__ == "__main__":
    main()
