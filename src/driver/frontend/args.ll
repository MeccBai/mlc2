
@__mlc_argc = internal global i32 0
@__mlc_argv = internal global ptr null
define i64 @"std::env::intrinsics::argc"() {
  %n = load i32, ptr @__mlc_argc
  %count = zext i32 %n to i64
  ret i64 %count
}
define void @"std::env::intrinsics::arg"(ptr sret({ptr, i64}) align 8 %result, i64 %index) {
entry:
  %count = call i64 @"std::env::intrinsics::argc"()
  %valid = icmp ult i64 %index, %count
  br i1 %valid, label %read, label %fail
fail:
  call void @llvm.ubsantrap(i8 18)
  unreachable
read:
  %argv = load ptr, ptr @__mlc_argv
  %slot = getelementptr ptr, ptr %argv, i64 %index
  %text = load ptr, ptr %slot
  br label %scan
scan:
  %len = phi i64 [0, %read], [%next, %scan]
  %p = getelementptr i8, ptr %text, i64 %len
  %c = load i8, ptr %p
  %next = add i64 %len, 1
  %done = icmp eq i8 %c, 0
  br i1 %done, label %return, label %scan
return:
  store ptr %text, ptr %result
  %size = getelementptr {ptr, i64}, ptr %result, i32 0, i32 1
  store i64 %len, ptr %size
  ret void
}
declare void @llvm.ubsantrap(i8 immarg)
