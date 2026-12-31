//! Bundled, self-contained language examples. No compiler or runtime dependency.
use std::fmt::Write;

pub struct Example {
    pub name: &'static str,
    pub description: &'static str,
    pub source: &'static str,
    pub category: &'static str,
    pub expected_stdout: &'static str,
}

macro_rules! example {
    ($name:literal, $description:literal, $file:literal, $category:literal, $stdout:literal) => {
        Example {
            name: $name,
            description: $description,
            source: include_str!(concat!("../sources/", mlc_manifest::source_file!($file))),
            category: $category,
            expected_stdout: $stdout,
        }
    };
}

pub const EXAMPLES: &[Example] = &[
    example!(
        "hello-world",
        "Your first program: print text",
        "hello_world",
        "Basics",
        "Hello World!\n"
    ),
    example!(
        "variables",
        "var, val, const and explicit numeric casts",
        "variables",
        "Basics",
        "answer=42 counter=43 narrowed=44\nfraction=1.5\n"
    ),
    example!(
        "arrays",
        "Fixed arrays, indexing and byte-length string views",
        "arrays",
        "Basics",
        "Hello World!\nnumbers[1]=25\n"
    ),
    example!(
        "control-flow",
        "Range loops, if/else and value matching",
        "control_flow",
        "Basics",
        "sum=10\nmatched ten\n"
    ),
    example!(
        "while-loops",
        "while, break, continue and loop boundaries",
        "while_loops",
        "Basics",
        "sum=9\n"
    ),
    example!(
        "references",
        "Read-only references, mutable references and dereferencing",
        "references",
        "Basics",
        "value=42\n"
    ),
    example!(
        "compound-assignment",
        "Update a computed array slot exactly once",
        "compound_assignment",
        "Basics",
        "calls=1 score=42\n"
    ),
    example!(
        "functions",
        "Function parameters, return values and recursion",
        "functions",
        "Functions and generics",
        "fibonacci(10)=55\n"
    ),
    example!(
        "const-functions",
        "Export compile-time functions with loops and recursive helpers",
        "const_functions",
        "Functions and generics",
        "sum_squares(5)=30 factorial(5)=120\nruntime value=7\n"
    ),
    example!(
        "aliases",
        "Type, function and macro aliases with using",
        "aliases",
        "Functions and generics",
        "answer=42\n"
    ),
    example!(
        "pipelines",
        "Pipelines, argument unpacking and chained calls",
        "pipelines",
        "Functions and generics",
        "result=14\n"
    ),
    example!(
        "lazy-pipes",
        "Lazy mapping, filtering, limiting and zipping into containers",
        "lazy_pipes",
        "Functions and generics",
        "items=[14, 16, 18] last=18 count=3\n"
    ),
    example!(
        "function-pointers",
        "Function pointers and callback parameters",
        "function_pointers",
        "Functions and generics",
        "answer=42\n"
    ),
    example!(
        "generics",
        "Generic functions: inferred and explicit type arguments",
        "generics",
        "Functions and generics",
        "a=20 b=10\n"
    ),
    example!(
        "associated-generics",
        "Base::swap: type inference for associated functions",
        "associated_generics",
        "Functions and generics",
        "a=100 b=10 fa=80 fb=20\n"
    ),
    example!(
        "constraints",
        "Combine integer, signedness and bit-width constraints with &&",
        "constraints",
        "Functions and generics",
        "answer=42\n"
    ),
    example!(
        "environment",
        "Supply named env arguments or override the complete set",
        "environment",
        "Functions and generics",
        "ambient=23 explicit=41\n"
    ),
    example!(
        "operator-env",
        "Bind Add to a method with an environment parameter",
        "operator_env",
        "Functions and generics",
        "adjusted=33 explicit=55\n"
    ),
    example!(
        "documented-api",
        "Attach structured documentation to a generic function",
        "documented_api",
        "Functions and generics",
        "minimum=12\n"
    ),
    example!(
        "units",
        "Units, positional initialization and public fields",
        "units",
        "Types and resources",
        "point=(30,20)\n"
    ),
    example!(
        "generic-units",
        "Box<T> and structural type inference",
        "generic_units",
        "Types and resources",
        "value=42\n"
    ),
    example!(
        "index-operators",
        "Define Index and IndexMut and dereference their results",
        "index_operators",
        "Types and resources",
        "first=10 second=42\n"
    ),
    example!(
        "methods",
        "self, mut self, private fields and reference calls",
        "methods",
        "Types and resources",
        "value=42\n"
    ),
    example!(
        "enums",
        "Enum values and exhaustive matching",
        "enums",
        "Types and resources",
        "running\n"
    ),
    example!(
        "unions",
        "Unions with payloads and variant matching",
        "unions",
        "Types and resources",
        "value=42\n"
    ),
    example!(
        "if-variant",
        "Unpack a union with if val and if var",
        "if_variant",
        "Types and resources",
        "borrowed=41\nlocal=42\n"
    ),
    example!(
        "globals",
        "Static and runtime global initialization with a mutable local copy",
        "globals",
        "Types and resources",
        "counter=42\n"
    ),
    example!(
        "memory",
        "Resource allocation, initialization and explicit release",
        "memory",
        "Types and resources",
        "allocated value=42\n"
    ),
    example!(
        "resources",
        "Resource borrowing, ownership transfer and automatic cleanup",
        "resources",
        "Types and resources",
        "observed=21 result=42\n"
    ),
    example!(
        "virtual-dispatch",
        "Dispatch through borrowed views and a Mem-owned resource",
        "virtual_dispatch",
        "Types and resources",
        "borrowed=11,12 owned=42\n"
    ),
    example!(
        "resource",
        "Define a handle policy and observe cleanup after a move",
        "resource",
        "Types and resources",
        "closed=0\n"
    ),
    example!(
        "unsafe-object",
        "Move a resource into a single heap object and delete it once",
        "unsafe_object",
        "Types and resources",
        "value=42\nreleased=7\n"
    ),
    example!(
        "generic-resource",
        "Use a generic resource policy for a typed registration",
        "generic_resource",
        "Types and resources",
        "unregistered\n"
    ),
    example!(
        "nested-resources",
        "Replace a resource field in a null-initialized allocation",
        "nested_resources",
        "Types and resources",
        "released=0\nreleased=7\n"
    ),
    example!(
        "iterator-lifetime",
        "Grow a vector after the last use of an iterator",
        "iterator_lifetime",
        "Types and resources",
        "first=20 length=2\n"
    ),
    example!(
        "two-phase-borrow",
        "Read the receiver while evaluating a mutable call",
        "two_phase_borrow",
        "Types and resources",
        "second=1 third=7\n"
    ),
    example!(
        "async-read",
        "Overlap Windows file I/O with computation without a worker thread",
        "async_read",
        "Concurrency",
        "42 ready\n"
    ),
    example!(
        "threads",
        "Share an atomic counter between workers and join both tasks",
        "threads",
        "Concurrency",
        "2000\n"
    ),
    example!(
        "shared-owners",
        "Clone an Rc locally and send an Arc clone to a worker",
        "shared_owners",
        "Concurrency",
        "local owners=2\nsum=42 owners=1\n"
    ),
    example!(
        "mutex",
        "Protect two related counters with one scoped mutex guard",
        "mutex",
        "Concurrency",
        "items=200 total=600\n"
    ),
    example!(
        "macros",
        "Project Args.types, build a Tuple and forward its values",
        "macros",
        "Macros",
        "item=42\nitem=true\nitem=hello\n"
    ),
    example!(
        "type-bound-macros",
        "Generate methods with macro<T>, reflection and macro unit",
        "type_bound_macros",
        "Macros",
        "Point\nx=3\ny=4\nBox<i32>\nvalue=42\n"
    ),
    example!(
        "operator-pack",
        "Combine a custom Add overload with a constrained Pack<T>",
        "operator_pack",
        "Macros",
        "count=12\n"
    ),
    example!(
        "meta-options",
        "Inspect union alternatives and insert enum literals at compile time",
        "meta_options",
        "Macros",
        "last=9\n"
    ),
    example!(
        "meta-auto-call",
        "Select a Display implementation through one reference",
        "meta_auto_call",
        "Macros",
        "reading=42\n"
    ),
    example!(
        "strings",
        "String concatenation, equality, byte indexing, views and clone",
        "strings",
        "Standard library",
        "Hello, world!\nbytes=13 empty=false\ncopy=Hello, world! original=Hello, world!?\nhello, world! equal=true\n"
    ),
    example!(
        "vectors",
        "Concatenate vectors, compare elements and update through IndexMut",
        "vectors",
        "Standard library",
        "equal=true\nfirst=10 last=42 equal=false\n"
    ),
    example!(
        "formatting",
        "format!, print!, println! and escaped braces",
        "formatting",
        "Standard library",
        "answer=42 ready=true\n{value}=1.5\ndone\n\n"
    ),
    example!(
        "display",
        "Custom Display through the format interface",
        "display",
        "Standard library",
        "point=Point(3,4)\n"
    ),
    example!(
        "ranges",
        "Half-open ranges, strides and read-only loop bindings",
        "ranges",
        "Standard library",
        "plain=6 stepped=9\n"
    ),
    example!(
        "mutable-iterator",
        "Implement an iterator and update a value through a loop binding",
        "mutable_iterator",
        "Standard library",
        "value=42\n"
    ),
    example!(
        "iterator-constraints",
        "Compare IterValue<T> with an associated Item and a local alias",
        "iterator_constraints",
        "Standard library",
        "first=7\n"
    ),
    example!(
        "native-str",
        "Read-only strings, writable views and UTF-8 bytes",
        "native_str",
        "Standard library",
        "ascii=43 utf8=228\ntext=中 bytes=3\n"
    ),
    example!(
        "bit-operations",
        "Bit flags, shifts and numeric type limits",
        "bit_operations",
        "Standard library",
        "flags=9 low=1 max=255\n"
    ),
    example!(
        "option",
        "Handle both a present and a missing vector element",
        "option",
        "Standard library",
        "present=42 missing=-1\n"
    ),
    example!(
        "option-mut",
        "Update elements through get_mut and scoped match bindings",
        "option_mut",
        "Standard library",
        "first=11 second=21\n"
    ),
    example!(
        "result",
        "Return a typed failure and match it at the call site",
        "result",
        "Standard library",
        "quotient=7 error=1\n"
    ),
    example!(
        "standard-packs",
        "Construct a vector and sum homogeneous arguments",
        "standard_packs",
        "Standard library",
        "sum=15 length=3\n"
    ),
    example!(
        "ffi-resource",
        "Adopt a direct C allocation with an ffi-only resource policy",
        "ffi_resource",
        "Interoperability",
        "acquired\nfreed\n"
    ),
    example!(
        "c-interop",
        "C ABI declarations and NUL-terminated C strings",
        "c_interop",
        "Interoperability",
        "C printf: 42\nbyte=65\n"
    ),
];

pub fn find(name: &str) -> Option<&'static Example> {
    EXAMPLES.iter().find(|example| example.name == name)
}

// Project examples require several files and cannot use the single-file runner.
const DRIVER_FILES: &[(&str, &str)] = &[
    (
        "Project.toml",
        include_str!("../sources/driver/Project.toml"),
    ),
    ("names.mml", include_str!("../sources/driver/names.mml")),
    ("main.mml", include_str!("../sources/driver/main.mml")),
];

struct Bundle {
    name: &'static str,
    description: &'static str,
    command: &'static str,
    files: &'static [(&'static str, &'static str)],
}

const BUNDLES: &[Bundle] = &[
    Bundle {
        name: "specialization",
        description: "Select fixed and capped percentage discounts with enum-specialized Units and functions",
        command: "mlc run",
        files: &[
            (
                "Project.toml",
                include_str!("../sources/specialization/Project.toml"),
            ),
            (
                "src/pricing.mml",
                include_str!("../sources/specialization/src/pricing.mml"),
            ),
            (
                "src/fixed.mml",
                include_str!("../sources/specialization/src/fixed.mml"),
            ),
            (
                "src/percent.mml",
                include_str!("../sources/specialization/src/percent.mml"),
            ),
            (
                "src/main.mml",
                include_str!("../sources/specialization/src/main.mml"),
            ),
        ],
    },
    Bundle {
        name: "multi-module",
        description: "Compare weather readings using imports, re-exports and inferred generic types",
        command: "mlc run",
        files: &[
            (
                "Project.toml",
                include_str!("../sources/multi-module/Project.toml"),
            ),
            (
                "src/weather/reading.mml",
                include_str!("../sources/multi-module/src/weather/reading.mml"),
            ),
            (
                "src/weather.mml",
                include_str!("../sources/multi-module/src/weather.mml"),
            ),
            (
                "src/main.mml",
                include_str!("../sources/multi-module/src/main.mml"),
            ),
        ],
    },
    Bundle {
        name: "embedded",
        description: "STM32F103C8T6 firmware with Cortex-M3 startup and interrupt vectors",
        command: "mlc build",
        files: &[
            (
                "Project.toml",
                include_str!("../../../docs/language/embedded/Project.toml"),
            ),
            (
                "Board.toml",
                include_str!("../../../docs/language/embedded/Board.toml"),
            ),
            (
                "src/main.mml",
                include_str!("../../../docs/language/embedded/src/main.mml"),
            ),
        ],
    },
    Bundle {
        name: "driver",
        description: "Generate an enum-to-string function with reflection and inject",
        command: "mlc run app",
        files: DRIVER_FILES,
    },
];

fn bundle(name: &str) -> Option<&'static Bundle> {
    BUNDLES.iter().find(|b| b.name == name)
}

pub struct Project {
    pub command: &'static str,
    pub name: &'static str,
    pub files: Vec<(&'static str, String)>,
}

/// The first file is always the runnable entry. Preview and export use identical bytes.
pub fn project(name: &str) -> Result<Project, String> {
    if let Some(bundle) = bundle(name) {
        let mut files: Vec<_> = bundle
            .files
            .iter()
            .map(|&(path, text)| (path, text.to_owned()))
            .collect();
        files.reverse();
        return Ok(Project {
            name: bundle.name,
            command: bundle.command,
            files,
        });
    }
    let example =
        find(name).ok_or_else(|| format!("Unknown example `{name}`; run 'mlc example list'"))?;
    let main = example
        .source
        .lines()
        .enumerate()
        .map(
            |(index, line)| {
                if index == 1 { "// Run: mlc run" } else { line }
            },
        )
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let manifest = format!(
        r#"[Project]
Name = "{name}"
Version = "0.1.0"
OutputDir = "build"

[[Project.Targets]]
Name = "{name}"
Type = "bin"
Entry = "src/main.mml"
Requires = [
    {{ Name = "std", Version = "Latest", Type = "Source" }},
    {{ Name = "c_std", Version = "Latest", Type = "Source" }},
    {{ Name = "system", Version = "Latest", Type = "Source" }},
]
"#
    );
    Ok(Project {
        name: example.name,
        command: "mlc run",
        files: vec![("src/main.mml", main), ("Project.toml", manifest)],
    })
}

pub fn catalog() -> impl Iterator<Item = (&'static str, &'static str, &'static str)> {
    EXAMPLES
        .iter()
        .map(|e| (e.name, e.category, e.description))
        .chain(BUNDLES.iter().map(|b| (b.name, "Projects", b.description)))
}

/// Project examples support both an overview and exact per-file output.
pub fn render(name: &str) -> Result<String, String> {
    if name == "list" {
        let mut output = format!(
            "MLC examples ({} total, grouped in learning order)\nBrowse: mlc example\nCreate project: mlc example <name> -o <directory>\nView source: mlc example <name>\nSave and run: mlc example hello-world > {file}\n              mlc run {file}\nEach source includes explanations and expected output.\n",
            catalog().count(),
            file = mlc_manifest::source_file!("hello"),
        );
        let mut category = "";
        for (name, group, description) in catalog() {
            if category != group {
                category = group;
                writeln!(output, "\n[{category}]").unwrap();
            }
            writeln!(output, "{name:<22} {description}").unwrap();
        }
        return Ok(output);
    }
    if let Some(bundle) = bundle(name) {
        let mut output = format!(
            "{}\nmlc example {name} -o {name}\ncd {name}\n{}\n",
            bundle.description, bundle.command
        );
        for (file, source) in bundle.files {
            write!(output, "\n--- {file} ---\n{source}").unwrap();
        }
        return Ok(output);
    }
    if let Some((name, file)) = name.split_once('/')
        && let Some(bundle) = bundle(name)
        && let Some((_, source)) = bundle.files.iter().find(|(path, _)| *path == file)
    {
        return Ok((*source).to_owned());
    }
    find(name)
        .map(|example| example.source.to_owned())
        .ok_or_else(|| format!("Unknown example `{name}`; run 'mlc example list'"))
}

#[cfg(test)]
mod tests;
