//! The command line of the expander.
//!
//! `swarmops-expand <input.rs> <output.rs>` expands one file. `--tree <src-dir> <out-dir>`
//! expands every `.rs` file under a directory into the same relative path under another, or
//! in place when the two are the same. `--inventory <dir>…` counts what the deriving items
//! under the directories use.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "usage: swarmops-expand <input.rs> <output.rs>
       swarmops-expand --tree <src-dir> <out-dir>
       swarmops-expand --inventory <dir>...";

/// Collects the `.rs` files under `dir`, sorted by path.
fn rust_files(dir: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| format!("{}: {error}", dir.display()))?;
        paths.push(entry.path());
    }
    paths.sort();
    for path in paths {
        if path.is_dir() {
            rust_files(&path, files)?;
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
    Ok(())
}

/// Reads a source file.
fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))
}

/// Writes `text` to `path`, unless the file holds it already.
fn write(path: &Path, text: &str) -> Result<(), String> {
    if fs::read_to_string(path).is_ok_and(|old| old == text) {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("{}: {error}", parent.display()))?;
    }
    fs::write(path, text).map_err(|error| format!("{}: {error}", path.display()))
}

/// Expands the file at `input` into `output`; says whether the two differ.
fn expand_file(input: &Path, output: &Path) -> Result<bool, String> {
    let src = read(input)?;
    let name = input.display().to_string();
    let expanded =
        swarmops_expand::expand(&src).map_err(|error| error.in_file(&name).to_string())?;
    write(output, &expanded)?;
    Ok(expanded != src)
}

/// Expands every source file under `src` into `out`. A file that fails is reported and left
/// unwritten, and the rest are still expanded.
fn expand_tree(src: &Path, out: &Path) -> Result<(), String> {
    let mut files = Vec::new();
    rust_files(src, &mut files)?;
    let (mut changed, mut failed) = (0, 0);
    for file in &files {
        let relative = file.strip_prefix(src).map_err(|error| error.to_string())?;
        match expand_file(file, &out.join(relative)) {
            Ok(true) => changed += 1,
            Ok(false) => {}
            Err(message) => {
                eprintln!("{message}");
                failed += 1;
            }
        }
    }
    println!("{} files, {changed} expanded, {failed} failed", files.len());
    if failed == 0 {
        Ok(())
    } else {
        Err(format!("{failed} files were not expanded"))
    }
}

/// Prints the counts of what the deriving items under `dirs` use.
fn inventory(dirs: &[String]) -> Result<(), String> {
    let mut counts = BTreeMap::new();
    for dir in dirs {
        let mut files = Vec::new();
        rust_files(Path::new(dir), &mut files)?;
        for file in files {
            let name = file.display().to_string();
            swarmops_expand::inventory(&read(&file)?, &mut counts)
                .map_err(|error| error.in_file(&name).to_string())?;
        }
    }
    for (fact, count) in counts {
        println!("{count:6}  {fact}");
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let texts: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match texts.as_slice() {
        ["--tree", src, out] => expand_tree(Path::new(src), Path::new(out)),
        ["--inventory", _, ..] => inventory(&args[1..]),
        [input, output] if !input.starts_with("--") => {
            expand_file(Path::new(input), Path::new(output)).map(|_| ())
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("swarmops-expand: {message}");
            ExitCode::FAILURE
        }
    }
}
