import std::builtin;
import std::mem;
import std::fmt;

export unit Success<T> {
    pub value: T;
};

export unit Failure<T> {
    pub error: T;
};

export union Result<T, U> [Success<T>, Failure<U>];

export unit None {};

export union Option<T> [T, None];

export Result<T,U>::func unwrap(self) -> T {
    match (value = self) {
        Success<T> => {
            return $value.value;
        },
        _ => {
            val localtin = std::builtin::source_location();
            std::fmt::eprintln!("Unwrap failed in {}",localtin);
            std::builtin::abort();
        }
    }
}

export Option<T>::func unwrap(self) -> T {
    match (value = self) {
        T => {
            return $value;
        },
        _ => {
            val localtin = std::builtin::source_location();
            std::fmt::eprintln!("Unwrap failed in {}",localtin);
            std::builtin::abort();
        }
    }
}
