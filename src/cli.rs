use clap::{Parser, Subcommand, ValueEnum};
use std::path::PathBuf;
use std::sync::OnceLock;

/// Runtime version banner. Add copyright, toolchain or installation details here.
pub fn version() -> &'static str {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(|| {
        let installation = std::env::current_exe()
            .ok()
            .and_then(|path| path.parent().map(|parent| parent.to_path_buf()))
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "unknown".into());
        format!(
            "{}\nCopyright (c) 2026 Mecc\nHost: {}\nInstalled at: {}",
            env!("CARGO_PKG_VERSION"),
            mlc_builder::paths::HOST_TRIPLET,
            installation,
        )
    })
}

#[derive(Debug, Clone, Parser)]
#[command(
    version = version(),
    about = "MLC compiler and project builder"
)]
pub struct Cli {
    #[arg(skip)]
    pub package_requires: Option<Vec<mlc_builder::packages::Requirement>>,
    #[arg(skip)]
    pub package_identity: Option<(PathBuf, String)>,
    #[arg(skip)]
    pub package_ctfe_max_time: Option<std::time::Duration>,
    /// Emit one JSON result instead of human-readable output.
    #[arg(long, global = true)]
    pub json: bool,
    /// Rebuild an executable without reading or publishing project build caches.
    #[arg(long, global = true)]
    pub instant: bool,
    /// Show output from successful compile-time evaluations.
    #[arg(long, global = true)]
    pub ctfe_out: bool,
    /// Build without optimization or debugging information.
    #[arg(long = "default", global = true, conflicts_with_all = ["debug", "release", "rel_with_info"])]
    pub default_mode: bool,
    /// Build without optimization, with debugging information.
    #[arg(long, global = true, conflicts_with_all = ["release", "rel_with_info"])]
    pub debug: bool,
    /// Build with optimization, without debugging information.
    #[arg(long, global = true)]
    pub release: bool,
    /// Build with optimization and debugging information.
    #[arg(long, global = true, conflicts_with = "release")]
    pub rel_with_info: bool,
    #[command(subcommand)]
    pub command: Commands,
    /// Build output directory.
    #[arg(short, long, global = true)]
    pub output: Option<PathBuf>,
    #[arg(long, global = true)]
    pub triplet: Option<String>,
    #[arg(long = "type", value_enum, global = true)]
    pub kind: Option<Kind>,
    /// Extra library root; triplet is appended automatically.
    #[arg(long = "lib-dir", global = true)]
    pub lib_dirs: Vec<PathBuf>,
    #[arg(long, global = true)]
    pub config: Option<PathBuf>,
    /// Override the triplet's bundled linker executable.
    #[arg(long, global = true)]
    pub linker: Option<PathBuf>,
    /// Override the runtime directory for the selected triplet (no triplet appended).
    #[arg(long, global = true)]
    pub runtime_dir: Option<PathBuf>,
    /// Override tools/llvm-ar in the compiler installation.
    #[arg(long, global = true)]
    pub archiver: Option<PathBuf>,
    /// Extra native linker argument (use --link-arg=-lfoo for options starting with '-').
    #[arg(long = "link-arg", global = true)]
    pub link_args: Vec<String>,
    /// Shared build workers across all targets and phases. Defaults to available logical CPUs.
    #[arg(short = 'j', long, global = true)]
    pub jobs: Option<usize>,
}

#[derive(Debug, Clone, Subcommand)]
pub enum Commands {
    /// Compile and install a library target into the MLC package catalogue.
    Install {
        target: String,
        #[arg(long, value_enum, default_value = "source")]
        package_type: InstallType,
    },
    /// Remove build products for every profile, keeping compiler caches.
    Clean {
        /// Delete the entire output directory, including all caches.
        #[arg(long)]
        all: bool,
    },
    /// Prepare registered Source packages in their own cache directories.
    Setup {
        /// Prepare only the specified package versions (NAME@VERSION, repeatable).
        #[arg(long = "package", value_name = "NAME@VERSION")]
        packages: Vec<String>,
    },
    /// Create a new project directory with a manifest and an entry source file.
    Init { project: PathBuf },
    /// Format one source file, or all project sources when no input is given.
    Fmt {
        input: Option<PathBuf>,
        /// Normalize identifier spelling along with layout.
        #[arg(long)]
        rename: bool,
    },
    /// Generate LLVM IR only, without object emission or linking.
    Ll { input: PathBuf },
    /// Convert a restricted C header or declaration TOML to a binary symbol table.
    Symbols {
        input: PathBuf,
        /// Declaration module name; defaults to the input filename stem.
        #[arg(long)]
        module: Option<String>,
    },
    /// Browse examples, print <name> or list, or create a project with <name> -o <directory>.
    Example { name: Option<String> },
    /// Build a source entry file (ignoring Project.toml), a named target, or all targets.
    Build { target: Option<String> },
    /// Check the same targets as build without generating target code or linking.
    Check { target: Option<String> },
    /// Build and run a source file, a named bin, or the project's only bin.
    Run { target: Option<String> },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Kind {
    Bin,
    Static,
    Shared,
}

impl From<Kind> for mlc_builder::project::TargetKind {
    fn from(kind: Kind) -> Self {
        match kind {
            Kind::Bin => Self::Bin,
            Kind::Static => Self::Static,
            Kind::Shared => Self::Shared,
        }
    }
}

impl Cli {
    pub fn build_mode(
        &self,
        configured: mlc_builder::project::BuildMode,
    ) -> mlc_builder::project::BuildMode {
        use mlc_builder::project::BuildMode;
        if self.default_mode {
            BuildMode::Default
        } else if self.debug {
            BuildMode::Debug
        } else if self.release {
            BuildMode::Release
        } else if self.rel_with_info {
            BuildMode::RelWithInfo
        } else {
            configured
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mlc_builder::project::BuildMode;
    #[test]
    fn version_flags_display_the_runtime_banner() {
        for flag in ["--version", "-V"] {
            let error = Cli::try_parse_from(["mlc", flag]).unwrap_err();
            assert_eq!(error.kind(), clap::error::ErrorKind::DisplayVersion);
            let banner = error.to_string();
            assert!(banner.contains(env!("CARGO_PKG_VERSION")));
            assert!(banner.contains(&format!(
                "Host: {}",
                mlc_manifest::Target::default().triplet()
            )));
            assert!(banner.contains("Copyright (c) 2026 Mecc"));
            let executable = std::env::current_exe().unwrap();
            assert!(banner.contains(&executable.parent().unwrap().display().to_string()));
        }
    }

    #[test]
    fn four_modes_override_configuration_and_are_mutually_exclusive() {
        let modes = [
            ("--default", BuildMode::Default),
            ("--debug", BuildMode::Debug),
            ("--release", BuildMode::Release),
            ("--rel-with-info", BuildMode::RelWithInfo),
        ];
        let default = Cli::try_parse_from(["mlc", "build", "main.mml"]).unwrap();
        assert_eq!(default.build_mode(BuildMode::default()), BuildMode::Default);
        assert_eq!(
            default.build_mode(BuildMode::RelWithInfo),
            BuildMode::RelWithInfo
        );
        for removed in ["--optimize", "--no-optimize"] {
            assert!(Cli::try_parse_from(["mlc", "build", "main.mml", removed]).is_err());
        }
        for (flag, mode) in modes {
            let cli = Cli::try_parse_from(["mlc", "build", "main.mml", flag]).unwrap();
            assert_eq!(cli.build_mode(BuildMode::Debug), mode);
            for (other, _) in modes {
                if other != flag {
                    assert!(
                        Cli::try_parse_from(["mlc", "build", "main.mml", flag, other]).is_err()
                    );
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum InstallType {
    Source,
    Static,
    Shared,
}
