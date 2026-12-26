"""Windows. Build mlc-build --release --features bench-single-cgu first.
Set BENCH_CLI=1 and BENCH_TOOLS=normal,instant,cargo,rustc for CLI comparison with Cargo dev incremental.
Set BENCH_TOOLS=normal,before and BENCH_BEFORE to a previous mlc-build executable for paired builds.
Set BENCH_CGU=1,125,250,500,1000,2000,4000,1048576 for clean KiB sweep vs rustc.
Set BENCH_IO=1,2,4,8,12,16,off to compare module publication limits.
BENCH_WORKERS fixes the Rayon pool size for this sweep.
"""
import os, re, statistics, subprocess, sys, tempfile, time
from pathlib import Path

width, rounds = map(int, sys.argv[1:] or (50, 3))
base = Path(__file__).resolve().parents[1]
root = Path(tempfile.mkdtemp(prefix="medium-", dir=base / "target"))
print(root, flush=True)
cli = os.getenv("BENCH_CLI") == "1"
mlc = base / "target/release" / ("mlc.exe" if cli else "mlc-build.exe")
sdk = Path(os.environ["MLC"])
rustc, cargo = [subprocess.check_output(["rustup", "which", name], text=True).strip()
                for name in ("rustc", "cargo")]
env = dict(os.environ, CARGO_HOME=str(root / "cargo"), CARGO_INCREMENTAL="0",
           RUSTC=rustc, PATH=str(sdk) + os.pathsep + os.environ["PATH"], MLC_TIMINGS="1")
for key in ("RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER", "CARGO_BUILD_RUSTC_WRAPPER",
            "CARGO_TARGET_DIR", "RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS"):
    env.pop(key, None)
(root / "Cargo.toml").write_text("""[workspace]
[package]
name="medium"
version="0.1.0"
edition="2024"
[[bin]]
name="medium"
path="main.rs"
[profile.dev]
debug=0
incremental=false
[profile.release]
lto="fat"
codegen-units=1
""")
(root / "config.toml").touch()
subprocess.run([cargo, "generate-lockfile", "--offline"], cwd=root, env=env, check=True)
count = width * 10

def module(i, rust, edit):
    deps = [] if i < width else [i-width, (i//width-1)*width+(i+1)%width]
    lines = [f"import m{d};" for d in deps] if not rust else []
    name = "pub fn" if rust else "export func"
    lines.append(f"{name} eval(seed:i32) -> i32 {{")
    prefix = "crate::" if rust else ""
    value = " + ".join(f"{prefix}m{d}::eval(seed)" for d in deps) or "seed"
    lines.append("    " + ("let mut" if rust else "var") + f" x = {value} + {i+1};")
    for j in range(15):
        lines.extend([f"    x = (x * 7 + {i+j+1}) % 100003;",
                      f"    if x < {1000+j*400} {{" if rust else f"    if (x < {1000+j*400}) {{",
                      f"        x = x + {j+1};", "    } else {",
                      f"        x = x - {j+1};", "    }"])
    lines.extend([f"    return x + {int(edit)};", "}"])
    return "\n".join(lines)

for rust, ext in [(False, "mml"), (True, "rs")]:
    for i in range(count):
        (root/f"m{i}.{ext}").write_text(module(i, rust, False))
    last = range(count-width, count)
    decl = [f"mod m{i};" for i in range(count)] if rust else [f"import m{i};" for i in last]
    calls = " + ".join(f"m{i}::eval(23)" for i in last)
    main = ("fn main() { std::process::exit(" + calls + "); }" if rust else
            "func main() -> i32 { return " + calls + "; }")
    (root/f"main.{ext}").write_text("\n".join(decl+[main]))

cgu = os.getenv("BENCH_CGU")
expected = {}
def bench(tool, release, n):
    path = root / f"{tool}-{release}-{n}"
    path.mkdir()
    local = env.copy()
    if tool == "cargo" and cli and not release:
        local["CARGO_INCREMENTAL"] = "1"
    executable = mlc
    if tool == "before":
        executable = Path(os.environ["BENCH_BEFORE"]).resolve(strict=True)
        tool = "normal"
    snapshots = {}
    budget = tool.removeprefix("kib-") if tool.startswith("kib-") else None
    if budget: tool = "single"
    sweep = tool.startswith("io-")
    if sweep:
        limit = tool.removeprefix("io-")
        if limit == "off":
            local.pop("MLC_IO_JOBS", None)
        else:
            local["MLC_IO_JOBS"] = limit
        tool = "normal"
    if tool in ("single", "normal", "instant"):
        local.pop("MLC_CGU_KIB", None)
        if tool == "single": local["MLC_CGU_KIB"] = budget or "1048576"
        cmd = [executable, "build", "main.mml", "--release" if release else "--default",
               "-o", path, "--config", "config.toml", "--triplet", "x86_64-pc-windows-msvc",
               "--linker", sdk/"tools/lld-link.exe", "--runtime-dir", sdk/"runtimes/x86_64-pc-windows-msvc"]
        if tool == "instant": cmd.append("--instant")
    elif tool == "cargo":
        cmd = [cargo, "build", "--offline", "-vv", "--target-dir", path]
        if release: cmd.append("--release")
    else:
        cmd = [rustc, "--edition=2024", "--crate-name", "medium", "main.rs",
               "-Cdebuginfo=0", "-o", path/"medium.exe"]
        if release: cmd += ["-Copt-level=3", "-Clto=fat", "-Ccodegen-units=1"]
    if sweep or budget:
        cmd.extend(["-j", os.getenv("BENCH_WORKERS", str(os.cpu_count()))])
    data = []
    for stage in (("clean",) if cgu else ("clean", "noop", "edit")):
        if stage == "noop" and tool in ("rustc", "single") and not cli: continue
        rust = tool in ("cargo", "rustc")
        if stage != "noop":
            (root/("m0.rs" if rust else "m0.mml")).write_text(module(0, rust, stage=="edit"))
        start = time.perf_counter()
        result = subprocess.run(cmd, cwd=root, env=local, capture_output=True)
        elapsed = (time.perf_counter()-start)*1000
        if tool == "normal" and not sweep:
            current = {x:x.stat().st_mtime_ns for x in path.rglob("*.obj")}
            print(path.name,stage,len(current),"objects, rewritten",sum(snapshots.get(x)!=mtime for x,mtime in current.items()),"groups",sum(x.parent.name==".cgu" for x in current),flush=True)
            snapshots = current
        log = (result.stdout+result.stderr).decode(errors="replace")
        (path/f"{stage}.log").write_text(log, encoding="utf-8")
        if result.returncode: raise RuntimeError(log[:1200],result.returncode)
        if tool=="cargo" and stage!="noop":
            assert "kache" not in log.lower() and "rustc.exe" in log and (("incremental=" in log) == (cli and not release))
        exe = path/("release" if release else "debug")/"medium.exe" if tool=="cargo" else next(path.rglob("main.exe" if tool in ("single","normal","instant") else "medium.exe"))
        code = subprocess.run([exe]).returncode
        assert 0 <= code <= width*101000 and expected.setdefault(stage,code)==code, (code,expected)
        row = dict(re.findall(r"\[timing\] build\.(\w+) ([\d.]+)",log))
        if tool in ("single","instant"):
            assert not (path/".syntax").exists() and not list(path.rglob("*.sym"))
        data.append(round(elapsed,2))
        if cgu:
            if budget:
                count = int(re.search(r"\[cgu\] count=(\d+)", log)[1])
                data.extend([count, *[float(row[key]) for key in ("frontend","partition","combined_object","link")]])
            print(path.name, data, code, flush=True)
        elif sweep:
            if stage == "clean":
                print(path.name, "wall", data[-1], "objects", row["object_graph"], flush=True)
                data.append(float(row["object_graph"]))
        else:
            print(tool,release,n,stage,data[-1],code,row,flush=True)
    return data

for release in [False,True]:
    tools = os.getenv("BENCH_TOOLS","single,rustc,normal,cargo").split(",")
    if limits := os.getenv("BENCH_IO"):
        tools = ["io-" + cap for cap in limits.split(",")]
        print("clean, object_graph, noop, edit (ms)", flush=True)
    if cgu:
        assert not limits
        tools = ["rustc", *["kib-" + v for v in cgu.split(",")]]
        print("wall, cgus, frontend, partition, emit, link (ms)", flush=True)
    samples = {t:[] for t in tools}
    for n in range(rounds):
        offset = n % len(tools)
        if limits or cgu:
            offset = ((n // 2) * (len(tools) // 2)) % len(tools)
        order = tools[offset:] + tools[:offset]
        if (limits or cgu) and n % 2:
            order.reverse()
        for t in order:
            samples[t].append(bench(t,release,n))
    print("median",release,{t:list(map(statistics.median,zip(*v))) for t,v in samples.items()},flush=True)
if not cgu: assert expected["edit"] != expected["clean"]
