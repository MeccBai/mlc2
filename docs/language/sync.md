# 线程同步

使用 `import std::sync;` 导入同步类型。可以通过共享引用把同步对象交给 `std::thread::spawn` 启动的工作线程。

| 类型 | 操作 |
| --- | --- |
| `std::sync::RwLock<T>` | `new(value)` 存入值，`read()` 获取共享读保护，`write()` 获取独占写保护。多个读保护可以同时存在，写保护等待其他保护释放。 |
| `std::sync::Once` | `new()` 创建一次性执行状态，`call_once(callback, input)` 由一个调用者执行 `func(T)` 回调。其他调用者等待回调结束。 `is_completed()` 查询是否已经结束，若回调正在执行则等待其结束。 |
| `std::sync::Channel<T>` | `new()` 创建可增长的 FIFO 队列，`send(value)` 返回 `None` 表示成功，关闭后则返回传入的值。 `recv()` 等待一个值，关闭且队列取空后返回 `None`。 `try_recv()` 在队列为空时立即返回 `None`。 `close()` 关闭发送端，已入队的值仍可取出。 |
| `std::sync::Barrier` | `new(count)` 创建固定参与人数的可复用屏障，`count` 为零时中止。 `wait()` 等到本轮所有参与者到达，最后到达者返回 `true`，其余返回 `false`。 |

`RwLock` 的保护对象离开作用域时自动解锁，且只能在取得保护的线程使用。读取保护提供 `get_ref()`。写入保护还提供 `get_mut()`。同一线程再次获取同一把锁前须释放已有保护。 `Once` 的回调须在返回前避免重新调用同一对象的 `call_once()` 或 `is_completed()`。

## 守卫的作用域

```mml standalone
import std::sync;

func main() -> i32 {
    val lock = std::sync::RwLock<i32>::new(40);
    anonymous {
        var write = lock.write();
        val value = write.get_mut();
        $value += 2;
    }
    val read = lock.read();
    return $read.get_ref() - 42;
}
```

写守卫在匿名作用域结束时释放。读守卫持有期间，其他线程仍可读。不要把从守卫借出的引用带出守卫的有效范围。

## 通道关闭与等待

```mml standalone
import std::sync;
import std::utils;

func main() -> i32 {
    val queue = std::sync::Channel<i32>::new();
    queue.send(42);
    queue.close();
    return queue.recv().unwrap() - 42;
}
```

`recv()` 返回 `std::utils::Option<T>`。上例显式导入 `std::utils` 来使用 `unwrap()`。

`Channel.recv()` 与 `Barrier.wait()` 在需要等待时释放内部互斥锁，短暂休眠后重新检查状态。休眠间隔和系统调度可能增加唤醒延迟。通道使用显式关闭，生产者结束时可调用 `close()`，让等待中的接收者在队列取空后退出。
