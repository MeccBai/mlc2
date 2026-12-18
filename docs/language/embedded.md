# 嵌入式开发 · STM32F103C8T6 固件入门

**从 [最小工程](embedded/) 开始。** 打开 [Project.toml](embedded/Project.toml) 选择 CPU 和目标平台，在 [Board.toml](embedded/Board.toml) 描述内存和中断，在 [src/main.mml](embedded/src/main.mml) 编写入口。采用这条路径时，MLC 生成复位入口、向量表和链接脚本，无需另找启动库或厂商汇编文件。

## 第一次构建

准备好 `mlc` 和支持 ARM 的 `ld.lld`。在工作目录执行以下 PowerShell 命令，目标目录 `firmware` 应尚不存在。

```powershell
mlc example embedded -o firmware
Set-Location ./firmware
mlc build
mlc build probe --release
```

两个产物分别是 `build/default/probe.elf` 和 `build/release/probe.elf`。后者启用 Full LTO。若链接器没有加入 PATH，可用 `mlc build --release --linker "C:\Develop\mlc\tools\ld.lld.exe"`，按实际安装位置替换路径。

**在项目目录运行 `mlc build`。** 直接传入 `src/main.mml` 会走单文件构建，跳过项目和板级配置。`mlc run` 不负责烧录。这个示例只验证启动和中断绑定，正常运行时停在循环中，没有串口输出或 LED 闪烁。

## 项目入口

```toml
[Project]
Name = "probe"
Version = "0.1.0"
OutputDir = "build"
Embedded = true
Board = "Board.toml"
Cpu = "cortex-m3"
Triplet = "thumbv7m-none-eabi"
Std = "None"

[[Project.Targets]]
Name = "probe"
Type = "bin"
Entry = "src/main.mml"
```

- `Embedded`、`Triplet`、`Cpu` 和板级文件由整个项目共享。所有目标都必须是 `bin`，目标表中不能再写 `Triplet`。多个固件可以各自指定 `Entry`。
- 自动启动支持 `thumbv7m-none-eabi` 和 `thumbv7em-none-eabi` 两种软浮点目标。请按芯片选择 CPU。
- `Std = "None"` 用于无标准库工程。外设驱动可写成项目内模块，例如在 `src/gpio.mml` 中定义并导出函数，在入口用 `import gpio;` 引入。内建能力仍需显式导入，例如 `import std::mem;`。裸机程序不要假设存在控制台、堆或操作系统服务。

## 复位后执行什么

```mml
#[c_abi]#
func main() {
    while (true) {}
}
```

复位入口将 `.data` 从 Flash 复制到 RAM，清零 `.bss`，执行模块全局初始化，然后调用 C ABI 的 `main`。`main` 返回后停在循环中。需要配置时钟、GPIO 或中断控制器时，在使用对应外设前自行初始化。自动启动不会调用厂商的 `SystemInit` 或 C 库的 `__libc_init_array`。

## 按芯片配置 Board.toml

本例按 [STM32F103C8T6 数据手册](https://www.st.com/resource/en/datasheet/stm32f103c8.pdf) 配置。Flash 从 `0x08000000` 开始，容量 64 KiB，RAM 从 `0x20000000` 开始，容量 20 KiB。**烧录前请按具体芯片和引导程序占用情况修改地址与容量。** 长度按字节填写。

```toml
[Memory.Flash]
Start = 0x08000000
Length = 0x10000

[Memory.Ram]
Start = 0x20000000
Length = 0x5000

[Placement]
Vectors = "Flash"
Code = "Flash"
Stack = "Ram"

[[Copy]]
Section = ".data"
Load = "Flash"
Run = "Ram"

[[Zero]]
Section = ".bss"
Region = "Ram"

[Interrupt]
"0" = "WWDG_IRQHandler"
```

可以声明多个 `[Memory.名称]`。在 `[Placement]` 中，`Vectors` 指定向量表所在区域，`Code` 指定代码和只读数据所在区域，`Stack` 指定可写数据和栈所在区域。初始栈顶取该区域末端并向下对齐到 8 字节。

当前只支持一个从 Code 区复制到 Stack 区的 `.data` 和一个在 Stack 区清零的 `.bss`。省略 `Copy` 和 `Zero` 仍执行这两步。更复杂的分段初始化需要自定义启动文件。

## 绑定中断

`[Interrupt]` 左侧是外部 IRQ 编号，范围为 0 到 239。右侧是处理函数符号。IRQ 0 对应向量表第 16 项（从 0 计），无需手动加 16。上面只列出窗口看门狗 IRQ 0。[完整板级文件](embedded/Board.toml) 按 [ST 的中断向量表](https://github.com/STMicroelectronics/cmsis-device-f1/blob/master/Source/Templates/gcc/startup_stm32f103xb.s) 列出 IRQ 0 至 42。示例没有启用看门狗。

```mml
#[interrupt(WWDG_IRQHandler)]#
func on_watchdog() {
    while (true) {}
}
```

属性中的名称必须与板级文件的符号一致。中断处理函数不能标记 `export`，也不能作为普通函数直接调用。已声明但未提供同名实现的中断会进入默认死循环，拼写错误可能仍然链接成功。注册向量不会自动使能中断。实际处理函数应按外设要求处理并清除中断来源。

## 已有厂商启动文件或链接脚本

| 项目提供的文件 | 构建行为 |
|---|---|
| `Board.toml` | 自动生成启动代码和链接脚本 |
| `Board.toml` 与 `LinkerScript` | 生成启动代码，使用指定脚本 |
| `Startup` 与 `LinkerScript`，无板级文件 | 使用 Clang 汇编启动文件，使用指定脚本 |

完整手动配置时，在 `[Project]` 下用以下两项替换 `Board`，并移走项目根目录的 `Board.toml` 和 `board.toml`。省略 `Board` 时会自动查找这两个文件，找到后优先使用自动启动。

```toml
Startup = "board/startup.s"
LinkerScript = "board/memory.ld"
```

路径相对项目根目录。手动汇编需要 PATH 中的 `clang`。自定义启动文件负责复位入口、数据初始化和调用 `main`，厂商启动代码引用的外部函数也要自行提供。

若只替换链接脚本，请保留 `ENTRY(Reset_Handler)` 和 `KEEP(*(.isr_vector))`，定义 `_estack`、`_sidata`、`_sdata`、`_edata`、`_sbss`、`_ebss`。

## 烧录前检查

安装 LLVM 命令行工具后，可直接检查 ELF。

```powershell
llvm-objdump -s -j .isr_vector build/release/probe.elf
llvm-nm build/release/probe.elf
```

按本例布局，向量表应位于 `0x08000000`。按小端读取，首个 32 位字为栈顶 `0x20005000`，第二个字为 `Reset_Handler` 地址加 Thumb 状态位。偏移 `0x40` 处应对应 `WWDG_IRQHandler`，可与 `Default_Handler` 对照排查绑定错误。
