//! Target-independent operations on native pointer/length strings.
pub(crate) const STR_EQ: &str = "__mlc_str_eq";
pub(crate) const STR_AT: &str = "__mlc_str_at";
pub(crate) const STR_VIEW: &str = "__mlc_str_view";

pub(crate) fn definition(name: &str) -> Option<(&'static str, bool)> {
    match name {
        STR_EQ => Some((EQ, false)),
        STR_AT => Some((AT, true)),
        STR_VIEW => Some((VIEW, true)),
        _ => None,
    }
}

const EQ: &str = r#"define internal i1 @__mlc_str_eq({ ptr, i64 } %a, { ptr, i64 } %b) memory(read) {
entry:
  %n = extractvalue { ptr, i64 } %a, 1
  %m = extractvalue { ptr, i64 } %b, 1
  %same_length = icmp eq i64 %n, %m
  br i1 %same_length, label %start, label %different
start:
  %ap = extractvalue { ptr, i64 } %a, 0
  %bp = extractvalue { ptr, i64 } %b, 0
  br label %loop
loop:
  %i = phi i64 [ 0, %start ], [ %next, %equal_byte ]
  %done = icmp eq i64 %i, %n
  br i1 %done, label %equal, label %compare
compare:
  %ax = getelementptr inbounds i8, ptr %ap, i64 %i
  %bx = getelementptr inbounds i8, ptr %bp, i64 %i
  %av = load i8, ptr %ax
  %bv = load i8, ptr %bx
  %same_byte = icmp eq i8 %av, %bv
  br i1 %same_byte, label %equal_byte, label %different
equal_byte:
  %next = add i64 %i, 1
  br label %loop
equal:
  ret i1 true
different:
  ret i1 false
}
"#;

const AT: &str = r#"define internal i8 @__mlc_str_at({ ptr, i64 } %text, i64 %index) {
entry:
  %n = extractvalue { ptr, i64 } %text, 1
  %ok = icmp ult i64 %index, %n
  br i1 %ok, label %get, label %invalid
get:
  %p = extractvalue { ptr, i64 } %text, 0
  %slot = getelementptr inbounds i8, ptr %p, i64 %index
  %byte = load i8, ptr %slot
  ret i8 %byte
invalid:
  call void @llvm.trap()
  unreachable
}
"#;

const VIEW: &str = r#"define internal { ptr, i64 } @__mlc_str_view({ ptr, i64 } %text, i64 %start, i64 %count) {
entry:
  %n = extractvalue { ptr, i64 } %text, 1
  %p = extractvalue { ptr, i64 } %text, 0
  %start_ok = icmp ule i64 %start, %n
  %remaining = sub i64 %n, %start
  %count_ok = icmp ule i64 %count, %remaining
  %in_range = and i1 %start_ok, %count_ok
  br i1 %in_range, label %check_start, label %invalid
check_start:
  %first = getelementptr inbounds i8, ptr %p, i64 %start
  %start_at_end = icmp eq i64 %start, %n
  br i1 %start_at_end, label %make_view, label %read_start
read_start:
  %first_byte = load i8, ptr %first
  %start_bits = and i8 %first_byte, -64
  %start_boundary = icmp ne i8 %start_bits, -128
  br i1 %start_boundary, label %check_end, label %invalid
check_end:
  %end = add i64 %start, %count
  %end_at_end = icmp eq i64 %end, %n
  br i1 %end_at_end, label %make_view, label %read_end
read_end:
  %last = getelementptr inbounds i8, ptr %first, i64 %count
  %last_byte = load i8, ptr %last
  %end_bits = and i8 %last_byte, -64
  %end_boundary = icmp ne i8 %end_bits, -128
  br i1 %end_boundary, label %make_view, label %invalid
make_view:
  %with_pointer = insertvalue { ptr, i64 } zeroinitializer, ptr %first, 0
  %result = insertvalue { ptr, i64 } %with_pointer, i64 %count, 1
  ret { ptr, i64 } %result
invalid:
  call void @llvm.trap()
  unreachable
}
"#;
