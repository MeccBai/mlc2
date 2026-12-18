//! Standalone example worker. Never initialize LLVM or read project configuration.
#[allow(dead_code)]
mod cli;
mod example_ui;
#[allow(dead_code)]
mod output;

use mlc_examples::Project;
use std::{
    fs,
    io::{self, IsTerminal, Write},
    path::Path,
};

fn generate(project: &Project, destination: &Path) -> Result<(), String> {
    // Reserve the new directory exclusively. No existing project is merged or replaced.
    let create = || -> io::Result<()> {
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::create_dir(destination)?;
        for (file, text) in &project.files {
            let path = destination.join(file);
            fs::create_dir_all(path.parent().unwrap())?;
            fs::File::create_new(path)?.write_all(text.as_bytes())?;
        }
        Ok(())
    };
    create().map_err(|e| {
        if e.kind() == io::ErrorKind::AlreadyExists {
            format!("Destination already exists: {}", destination.display())
        } else {
            format!("Cannot create project at {}: {e}", destination.display())
        }
    })
}

fn run(cli: cli::Cli) -> Result<i32, String> {
    let cli::Commands::Example { name } = cli.command else {
        return Err("mlc-example only accepts the example command".into());
    };
    if let Some(path) = cli.output {
        let name = name.ok_or("Specify an example before -o, e.g. mlc example unions -o unions")?;
        let project = mlc_examples::project(&name)?;
        generate(&project, &path)?;
        output::artifact("project", &path);
        output::info(format!(
            "Created project {} at {}",
            project.name,
            path.display()
        ));
    } else if name.is_none()
        && !output::enabled()
        && io::stdin().is_terminal()
        && io::stdout().is_terminal()
    {
        example_ui::browse().map_err(|e| e.to_string())?;
    } else {
        let text = mlc_examples::render(name.as_deref().unwrap_or("list"))?;
        if output::enabled() {
            output::info(text)
        } else {
            io::stdout()
                .lock()
                .write_all(text.as_bytes())
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(0)
}

fn main() {
    let result = run(output::parse()).map_err(Into::into);
    std::process::exit(output::finish("example", result));
}
