use std::time::Duration;
fn main() {
    if std::env::args().nth(1).as_deref() == Some("--worker") {
        let mut n = 0u32;
        mlc_host::serve(|request| {
            n += 1;
            unsafe { mlc_host::output(b"hello".as_ptr(), 5, 1) };
            match request {
                b"reject" => unsafe { mlc_host::output(b"rejected".as_ptr(), 8, 2) },
                b"hang" => std::thread::sleep(Duration::from_secs(20)),
                b"trap" => {
                    eprintln!("trap reason");
                    std::process::exit(7)
                }
                _ => {}
            }
            Ok(n.to_le_bytes().to_vec())
        })
        .unwrap();
        return;
    }
    let pool = mlc_host::Pool::new(&std::env::current_exe().unwrap(), "--worker");
    let call = |bytes: &[u8]| pool.execute(bytes, Duration::from_secs(2));
    assert_eq!(
        call(b"a").unwrap(),
        (1u32.to_le_bytes().to_vec(), b"hello\n".to_vec())
    );
    assert_eq!(
        call(b"b").unwrap(),
        (2u32.to_le_bytes().to_vec(), b"hello\n".to_vec())
    );
    let err = call(b"trap").unwrap_err();
    assert!(
        err.contains("trap reason") && err.contains("hello"),
        "{err}"
    );
    assert_eq!(call(b"c").unwrap().0, 1u32.to_le_bytes());
    let error = call(b"reject").unwrap_err();
    assert!(error.contains("hello\nrejected"), "{error}");
    assert_eq!(call(b"after rejection").unwrap().0, 1u32.to_le_bytes());
    assert!(
        pool.execute(b"hang", Duration::from_millis(50))
            .unwrap_err()
            .contains("exceeded MaxTime")
    );
    assert_eq!(call(b"d").unwrap().0, 1u32.to_le_bytes());
}
