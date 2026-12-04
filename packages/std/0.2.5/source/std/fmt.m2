import std::bit;
import std::meta;
import c_std::runtime;
import c_std::lib;
import c_std::io;
import std::base;
export using String = std::base::String;


export generic Display {
    pub func format(self) -> String;
};

// Private implementation detail. It never enters the module export table.
unit FormatWriter {
    output: $mut String;
    pattern: str;
    offset: u64;
    escape_index: u64;
};

pub FormatWriter::func new(pattern: str, output: $mut String) -> FormatWriter {
    return FormatWriter {output, pattern, 0, 0};
}

unit FormatPlan<P, E> {
    pub positions: P;
    pub escapes: E;
    pub escape_count: u64;
    pub valid: bool;
};

pub FormatWriter::func<E> append_to(mut self, end: u64, escapes: $E, count: u64) {
    val data = str::as_ptr(self -> pattern);
    while (self -> escape_index < count) {
        val escape = ($escapes)[self -> escape_index];
        if (escape >= end) {
            break;
        }
        self -> output -> append(str::from_parts(
            @data[self -> offset], escape - self -> offset + 1
        ));
        self -> offset = escape + 2;
        self -> escape_index += 1;
    }
    if (self -> offset < end) {
        self -> output -> append(str::from_parts(
            @data[self -> offset], end - self -> offset
        ));
    }
    self -> offset = end;
}


pub FormatWriter::func<T: Display, E> format(mut self, value: T, end: u64, escapes: $E, count: u64) {
    self -> append_to(end, escapes, count);
    var fragment = value.format();
    self -> output -> append(fragment.view());
    self -> offset = end + 2;
}


const func<P, E> scan_format(pattern: str) -> FormatPlan<P, E> {
    val data = str::as_ptr(pattern);
    val length = str::len(pattern);
    var holes = P{};
    var escaped = E{};
    val expected = size<P>() / size<u64>();
    var index: u64 = 0;
    var count: u64 = 0;
    var escape_count: u64 = 0;
    while (index < length) {
        val byte = data[index];
        if (byte == cast<i8>("{".first_byte()) || byte == cast<i8>("}".first_byte())) {
            index += 1;
            if (index >= length) {
                return FormatPlan<P, E>{holes, escaped, escape_count, false};
            }
            val next = data[index];
            if (byte == cast<i8>("{".first_byte()) && next == cast<i8>("}".first_byte())) {
                if (count >= expected) {
                    return FormatPlan<P, E>{holes, escaped, escape_count, false};
                }
                holes[count] = index - 1;
                count += 1;
            } else {
                if (byte != next) {
                    return FormatPlan<P, E>{holes, escaped, escape_count, false};
                }
                escaped[escape_count] = index - 1;
                escape_count += 1;
            }
        }
        index += 1;
    }
    return FormatPlan<P, E>{holes, escaped, escape_count, count == expected};
}


export macro func format!(
    pattern: str,
    args: std::meta::Args<std::fmt::Display>
) -> String
    pre plan = scan_format<[u64:args.count], [u64:str::len(pattern)]>(pattern)
    check plan.valid
{
    var output = String::with_capacity(str::len(pattern) + 32);
    anonymous {
        var writer = FormatWriter::new(pattern, @mut output);
        var index: u64 = 0;
        static for arg in args {
            writer.format(arg, plan.positions[index], @plan.escapes, plan.escape_count);
            index += 1;
        }
        writer.append_to(str::len(pattern), @plan.escapes, plan.escape_count);
    }
    return output;
}


// Integer conversion uses a stack buffer and one division per decimal digit.
// The unsigned magnitude also covers i64::MIN without signed negation overflow.
func decimal(value: u64, negative: bool) -> String {
    var bytes: [i8: 21] = "";
    var offset: u64 = 21; // 20 decimal digits plus a possible sign.
    val end = offset;
    var remaining = value;
    while (remaining >= 10) {
        val quotient = remaining / 10;
        offset = offset - 1;
        bytes[offset] = cast<i8>(
            remaining - quotient * 10
        ) + cast<i8>("0".first_byte());
        remaining = quotient;
    }
    offset = offset - 1;
    bytes[offset] = cast<i8>(remaining) + cast<i8>("0".first_byte());
    if (negative) {
        offset = offset - 1;
        bytes[offset] = cast<i8>("-".first_byte());
    }
    return String::from(str::from_parts(
        @bytes[offset],
        end - offset
    ));
}


func signed(value: i64) -> String {
    val negative = value < 0;
    var magnitude = cast<u64>(value);
    if (negative) {
        magnitude = cast<u64>(0) - magnitude;
    }
    return decimal(magnitude, negative);
}


func unsigned(value: u64) -> String {
    return decimal(value, false);
}


// The CRT supplies rounded significant digits only. Sign, punctuation, trailing
// zero removal and the general-format exponent policy live in this library.






func floating(value: f64) -> String {
    val representation = cast<$u64>(@value);
    val bits = $representation;
    const fraction_bits: u64 = 52;
    const exponent_bits: u64 = 11;
    const magnitude_mask: u64 = i64::max();
    const fraction_mask = std::bit::shl(cast<u64>(1), fraction_bits) - 1;
    const exponent_mask = std::bit::shl(cast<u64>(1), exponent_bits) - 1;
    val negative = std::bit::shr(bits, fraction_bits + exponent_bits) != 0;
    val fraction = bits & fraction_mask;
    val exponent = std::bit::shr(bits, fraction_bits) & exponent_mask;
    if (exponent == exponent_mask) {
        if (fraction != 0) {
            if (negative) {
                return String::from("-nan");
            }
            return String::from("nan");
        }
        if (negative) {
            return String::from("-inf");
        }
        return String::from("inf");
    }
    if ((bits & magnitude_mask) == 0) {
        if (negative) {
            return String::from("-0");
        }
        return String::from("0");
    }
    var digits: [i8: 32] = "";
    var decimal_point: i32 = 0;
    var sign: i32 = 0;
    if (c_std::runtime::_ecvt_s(
        @mut digits[0],
        cast<u64>(32),
        value,
        17,
        @mut decimal_point,
        @mut sign
    ) != 0) {
        std::builtin::abort();
    }
    var count: u64 = 0;
    while (count < 17 && digits[count] != cast<i8>("\0".first_byte())) {
        count = count + 1;
    }
    if (count == 0) {
        std::builtin::abort();
    }
    while (count > 1 && digits[count - 1] == cast<i8>("0".first_byte())) {
        count = count - 1;
    }
    var bytes: [i8: 32] = "";
    var length: u64 = 0;
    if (negative) {
        bytes[length] = cast<i8>("-".first_byte());
        length = length + 1;
    }
    val power = decimal_point - 1;
    if (power < - 4 || power >= 17) {
        bytes[length] = digits[0];
        length = length + 1;
        if (count > 1) {
            bytes[length] = cast<i8>(".".first_byte());
            length = length + 1;
            var i: u64 = 1;
            while (i < count) {
                bytes[length] = digits[i];
                length = length + 1;
                i = i + 1;
            }
        }
        bytes[length] = cast<i8>("e".first_byte());
        length = length + 1;
        var magnitude = power;
        if (power < 0) {
            bytes[length] = cast<i8>("-".first_byte());
            magnitude = 0 - power;
        } else {
            bytes[length] = cast<i8>("+".first_byte());
        }
        length = length + 1;
        if (magnitude >= 100) {
            bytes[length] = cast<i8>(magnitude / 100) + cast<i8>("0".first_byte());
            length = length + 1;
        }
        bytes[length] = cast<i8>((magnitude / 10) % 10) + cast<i8>("0".first_byte());
        length = length + 1;
        bytes[length] = cast<i8>(magnitude % 10) + cast<i8>("0".first_byte());
        length = length + 1;
    } else {
        if (decimal_point <= 0) {
            bytes[length] = cast<i8>("0".first_byte());
            bytes[length + 1] = cast<i8>(".".first_byte());
            length = length + 2;
            var zeros = 0 - decimal_point;
            while (zeros > 0) {
                bytes[length] = cast<i8>("0".first_byte());
                length = length + 1;
                zeros = zeros - 1;
            }
            var i: u64 = 0;
            while (i < count) {
                bytes[length] = digits[i];
                length = length + 1;
                i = i + 1;
            }
        } else {
            var i: u64 = 0;
            val point = cast<u64>(decimal_point);
            while (i < point || i < count) {
                if (i == point) {
                    bytes[length] = cast<i8>(".".first_byte());
                    length = length + 1;
                }
                if (i < count) {
                    bytes[length] = digits[i];
                } else {
                    bytes[length] = cast<i8>("0".first_byte());
                }
                length = length + 1;
                i = i + 1;
            }
        }
    }
    return String::from(
        str::from_parts(@bytes[0], length)
    );
}


api i8::func format(self) -> String {
    return signed(cast<i64>($self));
}


api i16::func format(self) -> String {
    return signed(cast<i64>($self));
}


api i32::func format(self) -> String {
    return signed(cast<i64>($self));
}


api i64::func format(self) -> String {
    return signed($self);
}


api u8::func format(self) -> String {
    return unsigned(cast<u64>($self));
}


api u16::func format(self) -> String {
    return unsigned(cast<u64>($self));
}


api u32::func format(self) -> String {
    return unsigned(cast<u64>($self));
}


api u64::func format(self) -> String {
    return unsigned($self);
}


api f32::func format(self) -> String {
    return floating(cast<f64>($self));
}


api f64::func format(self) -> String {
    return floating($self);
}


api bool::func format(self) -> String {
    if ($self) {
        return String::from("true");
    }
    return String::from("false");
}


api String::func format(self) -> String {
    return self -> clone();
}


// Use the same buffered CRT stream as C stdio, locking once per complete output.
// Explicit byte counts preserve embedded NULs and percent signs.






func write(text: str, stream_index: u32) {
    val length = str::len(text);
    val data = str::as_ptr(text);
    val stream = c_std::runtime::__acrt_iob_func(stream_index);
    var offset: u64 = 0;
    while (offset < length) {
        val written = c_std::io::fwrite(
            @data[offset],
            cast<u64>(1),
            length - offset,
            stream
        );
        if (written == 0) {
            return;
        }
        offset = offset + written;
    }
}


export macro func print!(
    pattern: str,
    args: std::meta::Args<std::fmt::Display>
) pre plan = scan_format<[u64:args.count], [u64:str::len(pattern)]>(pattern) check plan.valid {
    var output = String::with_capacity(str::len(pattern) + 32);
    anonymous {
        var writer = FormatWriter::new(pattern, @mut output);
        var index: u64 = 0;
        static for arg in args {
            writer.format(arg, plan.positions[index], @plan.escapes, plan.escape_count);
            index += 1;
        }
        writer.append_to(str::len(pattern), @plan.escapes, plan.escape_count);
    }
    write(output.view(), cast<u32>(1));
}


export macro func println!(
    pattern: str,
    args: std::meta::Args<std::fmt::Display>
) pre plan = scan_format<[u64:args.count], [u64:str::len(pattern)]>(pattern) check plan.valid {
    var output = String::with_capacity(str::len(pattern) + 32);
    anonymous {
        var writer = FormatWriter::new(pattern, @mut output);
        var index: u64 = 0;
        static for arg in args {
            writer.format(arg, plan.positions[index], @plan.escapes, plan.escape_count);
            index += 1;
        }
        writer.append_to(str::len(pattern), @plan.escapes, plan.escape_count);
    }
    output.push_byte(cast<i8>("\n".first_byte()));
    write(output.view(), cast<u32>(1));
}


api str::func format(self) -> String {
    return String::from($self);
}


export macro func eprint!(pattern: str, args: std::meta::Args<std::fmt::Display>) pre plan = scan_format<[u64:args.count], [u64:str::len(pattern)]>(pattern) check plan.valid {
    var output = String::with_capacity(str::len(pattern) + 32);
    anonymous {
        var writer = FormatWriter::new(pattern, @mut output);
        var index: u64 = 0;
        static for arg in args {
            writer.format(arg, plan.positions[index], @plan.escapes, plan.escape_count);
            index += 1;
        }
        writer.append_to(str::len(pattern), @plan.escapes, plan.escape_count);
    }
    write(output.view(), cast<u32>(2));
}

export macro func eprintln!(pattern: str, args: std::meta::Args<std::fmt::Display>) pre plan = scan_format<[u64:args.count], [u64:str::len(pattern)]>(pattern) check plan.valid {
    var output = String::with_capacity(str::len(pattern) + 32);
    anonymous {
        var writer = FormatWriter::new(pattern, @mut output);
        var index: u64 = 0;
        static for arg in args {
            writer.format(arg, plan.positions[index], @plan.escapes, plan.escape_count);
            index += 1;
        }
        writer.append_to(str::len(pattern), @plan.escapes, plan.escape_count);
    }
    output.push_byte(cast<i8>("\n".first_byte()));
    write(output.view(), cast<u32>(2));
}
