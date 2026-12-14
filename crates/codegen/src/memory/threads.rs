//! Adapt a single MML i32(ptr) callback to the platform thread ABI.
pub(super) fn runtime(windows: bool, bits: usize) -> String {
    let cc = if windows && bits == 32 {
        "x86_stdcallcc "
    } else {
        ""
    };
    let (decl, ret, create, wait) = if windows {
        (format!("declare dllimport {cc}ptr @CreateThread(ptr, i{bits}, ptr, ptr, i32, ptr)
declare dllimport {cc}i32 @WaitForSingleObject(ptr, i32)
declare dllimport {cc}i32 @CloseHandle(ptr)"),
        "i32",format!("%handle = call {cc}ptr @CreateThread(ptr null, i{bits} 0, ptr @__mlc_thread_entry, ptr %ctx, i32 0, ptr null)
  %ok = icmp ne ptr %handle, null"),
        format!("%status = call {cc}i32 @WaitForSingleObject(ptr %handle, i32 -1)
  %waited = icmp eq i32 %status, 0
  %closed = call {cc}i32 @CloseHandle(ptr %handle)
  %valid = icmp ne i32 %closed, 0
  %ok = and i1 %waited, %valid"))
    } else {
        (
            "declare i32 @pthread_create(ptr, ptr, ptr, ptr)
declare i32 @pthread_join(ptr, ptr)"
                .into(),
            "ptr",
            "%slot = alloca ptr
  %rc = call i32 @pthread_create(ptr %slot, ptr null, ptr @__mlc_thread_entry, ptr %ctx)
  %ok = icmp eq i32 %rc, 0
  %handle = load ptr, ptr %slot"
                .into(),
            "%status = call i32 @pthread_join(ptr %handle, ptr null)
  %ok = icmp eq i32 %status, 0"
                .into(),
        )
    };
    let size = 3 * bits / 8 + 1;
    let tls = if windows {
        "$__mlc_cancel_token = comdat any\n@__mlc_cancel_token = linkonce_odr thread_local global ptr null, comdat"
    } else {
        "@__mlc_cancel_token = weak_odr thread_local global ptr null"
    };
    format!(
        "{decl}
{tls}
define internal i1 @__mlc_thread_cancelled() {{
  %flag = load ptr, ptr @__mlc_cancel_token
  %host = icmp eq ptr %flag, null
  br i1 %host, label %main, label %worker
main:
  ret i1 false
worker:
  %state = load atomic i8, ptr %flag acquire, align 1
  %requested = icmp ne i8 %state, 0
  ret i1 %requested
}}
define internal {cc}{ret} @__mlc_thread_entry(ptr %ctx) {{
  %fn = load ptr, ptr %ctx
  %slot = getelementptr ptr, ptr %ctx, i32 1
  %data = load ptr, ptr %slot
  %flag = getelementptr ptr, ptr %ctx, i32 3
  store ptr %flag, ptr @__mlc_cancel_token
  call i32 %fn(ptr %data)
  ret {ret} zeroinitializer
}}
define internal i64 @__mlc_thread_start(ptr %fn, ptr %data) {{
  %ctx = call ptr @malloc(i{bits} {size})
  %failed = icmp eq ptr %ctx, null
  br i1 %failed, label %fail, label %start
start:
  store ptr %fn, ptr %ctx
  %field = getelementptr ptr, ptr %ctx, i32 1
  store ptr %data, ptr %field
  %flag = getelementptr ptr, ptr %ctx, i32 3
  store atomic i8 0, ptr %flag release, align 1
  {create}
  br i1 %ok, label %done, label %fail
done:
  %native = getelementptr ptr, ptr %ctx, i32 2
  store ptr %handle, ptr %native
  %id = ptrtoint ptr %ctx to i64
  ret i64 %id
fail:
  call void @abort()
  unreachable
}}
define internal void @__mlc_thread_wait(i64 %id, i1 %cancel) {{
  %ctx = inttoptr i64 %id to ptr
  %native = getelementptr ptr, ptr %ctx, i32 2
  %handle = load ptr, ptr %native
  %flag = getelementptr ptr, ptr %ctx, i32 3
  %request = zext i1 %cancel to i8
  store atomic i8 %request, ptr %flag release, align 1
  {wait}
  br i1 %ok, label %done, label %fail
done:
  call void @free(ptr %ctx)
  ret void
fail:
  call void @abort()
  unreachable
}}
"
    )
}
