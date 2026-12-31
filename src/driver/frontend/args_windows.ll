
; Keep the converted argument storage alive for every str view in the process.
@.shell = private constant [12 x i8] c"shell32.dll\00"
@.split = private constant [19 x i8] c"CommandLineToArgvW\00"
declare ptr @LoadLibraryExA(ptr, ptr, i32)
declare ptr @GetProcAddress(ptr, ptr)
declare ptr @GetCommandLineW()
declare ptr @LocalFree(ptr)
declare i32 @FreeLibrary(ptr)
declare ptr @GetProcessHeap()
declare ptr @HeapAlloc(ptr, i32, i64)
declare i32 @WideCharToMultiByte(i32,i32,ptr,i32,ptr,i32,ptr,ptr)

define internal void @__mlc_windows_args() {
entry:
  %lib = call ptr @LoadLibraryExA(ptr @.shell, ptr null, i32 2048)
  %missing = icmp eq ptr %lib, null
  br i1 %missing, label %fail, label %lookup
lookup:
  %split = call ptr @GetProcAddress(ptr %lib, ptr @.split)
  %unknown = icmp eq ptr %split, null
  br i1 %unknown, label %fail, label %parse
parse:
  %cmd = call ptr @GetCommandLineW()
  %wide = call ptr %split(ptr %cmd, ptr @__mlc_argc)
  %invalid = icmp eq ptr %wide, null
  br i1 %invalid, label %fail, label %allocate
allocate:
  %heap = call ptr @GetProcessHeap()
  %count = call i64 @"std::env::intrinsics::argc"()
  %size = mul i64 %count, 8
  %argv = call ptr @HeapAlloc(ptr %heap, i32 0, i64 %size)
  %oom = icmp eq ptr %argv, null
  br i1 %oom, label %fail, label %loop
loop:
  %i = phi i64 [0, %allocate], [%next, %save]
  %done = icmp eq i64 %i, %count
  br i1 %done, label %finish, label %convert
convert:
  %src = getelementptr ptr, ptr %wide, i64 %i
  %arg = load ptr, ptr %src
  %n = call i32 @WideCharToMultiByte(i32 65001,i32 0,ptr %arg,i32 -1,ptr null,i32 0,ptr null,ptr null)
  %bad = icmp sle i32 %n, 0
  br i1 %bad, label %fail, label %buffer
buffer:
  %length = zext i32 %n to i64
  %buf = call ptr @HeapAlloc(ptr %heap,i32 0,i64 %length)
  %null = icmp eq ptr %buf, null
  br i1 %null, label %fail, label %write
write:
  %written = call i32 @WideCharToMultiByte(i32 65001,i32 0,ptr %arg,i32 -1,ptr %buf,i32 %n,ptr null,ptr null)
  %ok = icmp eq i32 %written, %n
  br i1 %ok, label %save, label %fail
save:
  %dest = getelementptr ptr, ptr %argv, i64 %i
  store ptr %buf, ptr %dest
  %next = add i64 %i, 1
  br label %loop
finish:
  store ptr %argv, ptr @__mlc_argv
  call ptr @LocalFree(ptr %wide)
  call i32 @FreeLibrary(ptr %lib)
  ret void
fail:
  call void @llvm.ubsantrap(i8 18)
  unreachable
}
