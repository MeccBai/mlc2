# 调试信息

构建模式决定优化级别和调试信息，选项见 [CLI 构建模式](cli.md#构建模式)。调试时优先使用 `mlc run main.mml --debug`。需要观察优化后的代码时使用 `--rel-with-info`，此时部分语句可能合并或跳过，部分变量可能不可见。`--release` 默认启用 Full LTO，不生成调试信息。

Windows 下，启用调试信息后，PDB 与可执行文件位于同一目录。Debug 模式下可以查看函数参数和当前作用域内已初始化的局部变量，包括标量、引用、定长数组和 unit 成员。

- 普通函数可按源码行单步执行，泛型函数可进入模板源码。
- 单步执行通常跳过宏体和流水线阶段。参数中的显式函数调用仍可进入。
- 入口包装、初始化和析构辅助函数没有用户源码行号。

## 在 LLDB 中查看 unit 和 union

使用支持 Python 的 LLDB。每次调试会话导入一次格式化脚本，即可在 Debug 模式查看 unit 的完整类型名和成员。union 只显示当前分支及其数据。完整安装后，脚本位于 `mlc.exe` 旁边。直接使用仓库时，请将以下路径改为 `debugger/mlc_lldb.py` 的绝对路径。

```text
(lldb) command script import D:/mlc/mlc_lldb.py
(lldb) frame variable pair
(main::Pair) pair = main::Pair {
  x = 20
  y = 22
}
(lldb) frame variable choice
(main::Choice) choice = i32 {
  value = 42
}
```
