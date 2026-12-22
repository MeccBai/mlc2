# std::fs

`std::fs` 提供文件读写、目录操作和路径拼接。文件操作返回
`std::utils::Result<T, std::fs::Error>`。可以使用 `?` 传播失败。

```mml
import std::base;
import std::fs;
import std::utils;

using _ = {std::utils::Result, std::fs::Error};

func read_message(path:str) -> Result<std::base::String,Error> {
    var file = std::fs::File::open(path)?;
    return file.read();
}
```

- `File::open(path)` 以二进制模式打开现有文件。
- `File::create(path)` 以二进制写入模式创建文件，或截断已有文件。
- `File::append(path)` 以二进制追加模式打开文件，必要时创建文件。
- `file.read()` 从当前位置读到文件末尾，返回拥有数据的 `String`。调用方可以按字节访问数据，其中可以包含 NUL 和任意字节。
- `file.write(bytes)` 写入整个 `str` 的字节，成功时返回字节数。
- `file.flush()` 把缓冲数据交给操作系统。文件拥有者离开作用域时，文件会自动关闭。需要检查缓冲写入是否成功时，请显式调用 `flush()`。
- `read(path)` 和 `write(path, bytes)` 用于整文件操作。`write` 会创建或截断文件，写入字节并刷新缓冲区。
- `create_dir(path)` 创建一层目录。`remove_dir(path)` 删除一个空目录。`remove_file(path)` 删除文件。`rename(from, to)` 遵循平台对目标已存在时的重命名规则。
- `read_dir(path)` 在 Windows 和 Linux 上返回直接子项名称的 `Vec<String>`。名称按系统枚举顺序返回，省略 `.` 和 `..`。使用 `std::fs::path::join(path, name)` 拼接子项的路径。此函数使用正斜杠连接相对组件，保留原路径内容。
- 路径不能为空，也不能包含 NUL。Windows 使用系统窄字符 API 的路径编码。Linux 和 macOS 使用系统提供的字节路径。

## 错误与清理

`File::open` 的失败值是 `Failure<Error>`，可以用 `?` 向返回相同失败类型的外层函数传播。读写方法要求可变接收者，因为操作会改变流的位置或缓冲状态。要先释放文件再执行重命名，可以把打开和写入放在匿名作用域中。

```mml
import std::fs;
import std::utils;
using _ = {std::utils::Result, std::fs::Error};

func save(path:str, text:str) -> Result<u64,Error> {
    var file = std::fs::File::create(path)?;
    val count = file.write(text)?;
    file.flush()?;
    return Result{count};
}
```

`Error` 提供 `InvalidPath`、`Open`、`Read`、`Write`、`Flush`、`Rename`、`Remove` 和 `Directory`。这些分类不包含操作系统的原始错误码。

[完整用例](../../tests/std_cases/fs.mml)包含追加、重命名、目录遍历和跨缓冲区的二进制读写。请在空目录中运行，程序会创建并清理 `mlc-fs-test` 目录。
