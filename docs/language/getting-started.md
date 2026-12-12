# 第一次用 MLC

把工具链解压到一个目录，比如 `C:\MLC`。打开 PowerShell 7，把下面的路径换成放着 `mlc.exe` 的目录。前两行设置只在当前终端生效。

```powershell
$env:MLC = 'C:\MLC'
$env:Path = "$env:MLC;$env:Path"
mlc --version
mlc setup
```

`mlc setup` 会准备好标准库。等它跑完，找个空目录，试试第一个程序。

```powershell
mlc example hello-world > main.mml
mlc run main.mml
```

看到 `Hello World!` 就跑通了。打开 `main.mml`，把问候语换成自己的名字，再执行一次 `mlc run main.mml`。

## 接下来玩什么？

```powershell
mlc example list
mlc example vectors > vectors.mml
mlc run vectors.mml
```

试着把 `$joined[1] = 42;` 开头的 `$` 去掉，看看编译器怎么说。再读读 `mlc example index-operators`，你就能看到下标是怎么实现的。

**为什么这里没给完整文档？** 因为想留点东西让你慢慢体验～ 先挑个感兴趣的例子，改两行，跑一遍。想查具体规则的时候，[语言文档](README.md)就在这里。
