# Basic debugging information

Build modes are mutually exclusive; no separate -g option is exposed.

| CLI | Project.toml Mode | Optimization | Debug information |
| --- | --- | --- | --- |
| no flag / `--default` | `default` | off | off |
| `--debug` | `debug` | off | on |
| `--release` | `release` | on | off |
| `--rel-with-info` | `rel-with-info` | on | on |

For example, `mlc run main.mml --rel-with-info`. Existing `--optimize` and `--no-optimize` explicitly override only the optimization setting, without changing debug information.

Project builds may set any of the four `Mode` values above in [Project] or an individual [[Project.Targets]] table. Precedence: command line, target, project, unoptimized default. A standalone .mml entry continues to ignore Project.toml.

Windows builds with debug information produce a PDB beside the executable. In optimized builds, stepping may skip or combine source statements.

In a Debug build, the debugger can inspect function parameters and initialized local variables in their lexical scopes. It can display scalars, references, fixed arrays, and unit members using the target layout. Optimized builds may report some variables as unavailable.

- Ordinary functions have source line tables and can be stepped into.
- Generic functions can be stepped into at the template source.
- Stepping normally skips macro bodies. Explicit function calls in arguments remain debuggable.
- Stepping normally skips pipeline stages. Explicit function calls in their arguments remain debuggable.
- Generated entry, initialization and destruction helpers have no user line tables.

For active `union` variants in LLDB, import the MLC formatter once per
session. A full deployment installs `mlc_lldb.py` beside `mlc.exe`.
From a source checkout, use the absolute path to `debugger/mlc_lldb.py` instead.

```text
(lldb) command script import D:/mlc/mlc_lldb.py
(lldb) frame variable choice
(main::Choice) choice = i32 {
  value = 42
}
```

The formatter requires LLDB with Python and displays only the current
candidate and payload in Debug builds.
