// Copyright 2025 ecki
// SPDX-License-Identifier: Apache-2.0

use std::error::Error;
use std::fmt::Write;
use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, CommandFactory, Parser, Subcommand};
use qr_data_exchange::multi_part::{self, Payload, MAX_QR_TEXT_LENGTH};
use qr_data_exchange::service;
use tracing::{error, info, warn, Level};

const EXAMPLES: &str = "\
Examples:
  # Generate QR code(s) from a single file
  qr-data-exchange generate -i small_file.txt -o qrcode.png

  # Generate QR code(s) from multiple files and/or a folder
  qr-data-exchange generate -i file_a.txt file_b.pdf some_folder/

  # Read the password from a file, e.g. in scripts
  qr-data-exchange generate -i small_file.txt --password-file password.txt

  # Read QR code(s) and extract to a folder
  qr-data-exchange read -i qr_part1.png qr_part2.png -o restored/

  # Decrypt text directly
  qr-data-exchange decrypt -t \"BASE64STRING...\" -o restored/

  # Multi-part from text file
  qr-data-exchange decrypt --text-file qr_texts.txt -o restored/";

/// QR Data Exchange - Encrypted file transfer via QR codes (Multi-Part Support)
#[derive(Parser)]
#[command(version, after_help = EXAMPLES)]
struct Cli {
    /// Verbose output (debug mode)
    #[arg(short, long, global = true)]
    verbose: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Generates QR code(s) from one or more files/directories
    Generate(GenerateArgs),
    /// Reads one or more QR codes from images
    Read(ReadArgs),
    /// Decrypts QR code text(s) directly
    Decrypt(DecryptArgs),
}

/// Without these options, the password is asked for.
#[derive(Args)]
#[group(multiple = false)]
struct PasswordArgs {
    /// Read the password from the only line of this file ("-" for standard input)
    #[arg(long, value_name = "FILE")]
    password_file: Option<PathBuf>,
    /// Password. Not recommended: visible in the shell history and process list.
    /// Leave it out to be asked for the password, or use --password-file
    #[arg(short, long)]
    password: Option<String>,
}

#[derive(Args)]
struct GenerateArgs {
    /// Input file(s) and/or directory(ies)
    #[arg(short, long, required = true, num_args = 1..)]
    input: Vec<PathBuf>,
    /// Output file/prefix for QR code(s) (default: derived from input)
    #[arg(short, long)]
    output: Option<PathBuf>,
    #[command(flatten)]
    password: PasswordArgs,
    /// Maximum size per QR code in bytes
    #[arg(long, default_value_t = MAX_QR_TEXT_LENGTH)]
    max_size: usize,
    /// Show QR code text
    #[arg(long)]
    show_text: bool,
    /// Save QR texts to text file (for multi-part)
    #[arg(long)]
    save_texts: bool,
}

#[derive(Args)]
struct ReadArgs {
    /// QR code image file(s)
    #[arg(short, long, required = true, num_args = 1..)]
    input: Vec<PathBuf>,
    /// Output directory (automatically decrypts and extracts here if provided)
    #[arg(short, long)]
    output: Option<PathBuf>,
    #[command(flatten)]
    password: PasswordArgs,
    /// Show QR code texts
    #[arg(long)]
    show_text: bool,
}

#[derive(Args)]
struct DecryptArgs {
    /// QR code text (base64 encoded)
    #[arg(short, long, required_unless_present = "text_file", conflicts_with = "text_file")]
    text: Option<String>,
    /// File with QR texts (for multi-part)
    #[arg(long)]
    text_file: Option<PathBuf>,
    /// Output directory to extract the recovered files/folders into
    #[arg(short, long)]
    output: PathBuf,
    #[command(flatten)]
    password: PasswordArgs,
}

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn main() -> ExitCode {
    let cli = Cli::parse();
    tracing_subscriber::fmt()
        .with_max_level(if cli.verbose { Level::DEBUG } else { Level::INFO })
        .with_writer(std::io::stderr)
        .with_ansi(std::io::stderr().is_terminal())
        .with_target(false)
        .without_time()
        .init();

    let result = match cli.command {
        Some(Command::Generate(args)) => generate(args),
        Some(Command::Read(args)) => read(args),
        Some(Command::Decrypt(args)) => decrypt(args),
        None => {
            let _ = Cli::command().print_help();
            return ExitCode::FAILURE;
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            error!("{e}");
            ExitCode::FAILURE
        }
    }
}

impl PasswordArgs {
    /// With `repeat`, a password that is typed in has to be entered twice.
    fn get(self, repeat: bool) -> Result<String> {
        let password = if let Some(file) = self.password_file {
            read_password_file(&file).map_err(|e| format!("Cannot read password file: {e}"))?
        } else if let Some(password) = self.password.filter(|p| !p.is_empty()) {
            warn!(
                "A password given with -p/--password is visible in the shell history and process \
                 list. Leave it out to be asked for it, or use --password-file."
            );
            password
        } else {
            let password = prompt("Enter password: ")?;
            if repeat && !password.is_empty() && prompt("Repeat password: ")? != password {
                return Err("The passwords do not match.".into());
            }
            password
        };
        if password.is_empty() {
            return Err("Password cannot be empty.".into());
        }
        Ok(password)
    }
}

fn prompt(text: &str) -> Result<String> {
    Ok(rpassword::prompt_password(text).map_err(|e| format!("Password could not be read: {e}"))?)
}

fn read_password_file(path: &Path) -> Result<String> {
    let mut data = Vec::new();
    if path == Path::new("-") {
        std::io::stdin().read_to_end(&mut data)?;
    } else {
        data = std::fs::read(path)?;
    }
    parse_password(data)
}

fn parse_password(data: Vec<u8>) -> Result<String> {
    // The original message would contain parts of the password.
    let text = String::from_utf8(data).map_err(|_| "it is not UTF-8 text")?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    // Only the line break at the end is dropped; spaces may be part of the password.
    let text = text.strip_suffix('\n').unwrap_or(text);
    let text = text.strip_suffix('\r').unwrap_or(text);
    if text.contains(['\n', '\r']) {
        return Err("it must contain the password on a single line".into());
    }
    Ok(text.to_owned())
}

fn check_exists(paths: &[PathBuf]) -> Result<()> {
    match paths.iter().find(|path| !path.exists()) {
        Some(path) => Err(format!("Input path not found: {}", path.display()).into()),
        None => Ok(()),
    }
}

fn generate(args: GenerateArgs) -> Result<()> {
    check_exists(&args.input)?;
    // There is no password recovery, so a typo would make the data unreadable.
    let password = args.password.get(true)?;
    let payload = Payload::from_paths(&args.input, args.max_size)?;
    // Only a warning instead of a question, so that scripts don't get stuck.
    if let Some(warning) = payload.many_parts_warning() {
        warn!("{warning}");
    }
    let texts = payload.encrypt(&password)?;

    // Without --output, a single input lends its name to the QR code(s).
    let base = args.output.as_deref().unwrap_or(&args.input[0]);
    let dir = base.parent().unwrap_or(Path::new(""));
    let name = base
        .file_stem()
        .filter(|_| args.output.is_some() || args.input.len() == 1)
        .map_or("archive".into(), |stem| stem.to_string_lossy());
    let extension = args
        .output
        .as_deref()
        .and_then(Path::extension)
        .map_or("png".into(), |e| e.to_string_lossy());

    let total = texts.len();
    if total > 1 {
        info!("Content was split into {total} QR codes");
    }
    for (i, text) in texts.iter().enumerate() {
        let path = if total == 1 {
            dir.join(format!("{name}.{extension}"))
        } else {
            dir.join(format!("{name}_part{}_of_{total}.{extension}", i + 1))
        };
        // e.g. `-i photo.png` without -o must not replace the photo by its QR code.
        if let Ok(real) = path.canonicalize() {
            if args.input.iter().any(|input| input.canonicalize().is_ok_and(|input| input == real)) {
                return Err(format!(
                    "{} is an input file and would be overwritten, please choose another name with --output",
                    path.display()
                )
                .into());
            }
        }
        service::save(text, &path)?;
        info!("QR code {}/{total} saved: {}", i + 1, path.display());
    }
    if args.show_text && total == 1 {
        println!("\nQR code text:\n{}\n", texts[0]);
    }

    if args.save_texts {
        let path = dir.join(format!("{name}_qr_texts.txt"));
        let mut content = String::new();
        for (i, text) in texts.iter().enumerate() {
            writeln!(content, "# Part {}/{total}\n{text}\n", i + 1)?;
        }
        std::fs::write(&path, content).map_err(|e| format!("{}: {e}", path.display()))?;
        info!("QR texts saved: {}", path.display());
    }
    Ok(())
}

fn read(args: ReadArgs) -> Result<()> {
    check_exists(&args.input)?;
    let mut texts = Vec::new();
    for path in &args.input {
        texts.push(service::read(path).map_err(|e| format!("Error reading {}: {e}", path.display()))?);
    }
    info!("{} QR code(s) successfully read.", texts.len());

    if args.show_text {
        for (i, text) in texts.iter().enumerate() {
            println!("\n--- QR Code {} ---", i + 1);
            match text.char_indices().nth(200) {
                Some((end, _)) => println!("{}...", &text[..end]),
                None => println!("{text}"),
            }
        }
    }
    match args.output {
        Some(output) => extract(&texts, args.password, &output),
        None => Ok(()),
    }
}

fn decrypt(args: DecryptArgs) -> Result<()> {
    let text = match (args.text, args.text_file) {
        (Some(text), _) => text,
        (None, Some(path)) => {
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?
        }
        (None, None) => unreachable!("clap requires one of them"),
    };
    let texts = multi_part::split_texts(&text);
    info!("{} QR text(s) loaded", texts.len());
    extract(&texts, args.password, &args.output)
}

fn extract(texts: &[String], password: PasswordArgs, output: &Path) -> Result<()> {
    let password = password.get(false)?;
    let files = service::decrypt_to_dir(texts, &password, output)?;
    info!("{} file(s) extracted to: {}", files.len(), output.display());
    for file in files {
        info!("  {}", file.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_consistent() {
        Cli::command().debug_assert();
        let both = ["x", "read", "-i", "a", "-p", "x", "--password-file", "y"];
        assert!(Cli::try_parse_from(both).is_err());
    }

    #[test]
    fn password_file_content() {
        let parse = |data: &[u8]| parse_password(data.to_vec()).ok();
        assert_eq!(parse(b" p w \r\n").as_deref(), Some(" p w "));
        assert_eq!(parse("\u{feff}pässwort".as_bytes()).as_deref(), Some("pässwort"));
        assert_eq!(parse(b"a\nb\n"), None);
        assert_eq!(parse(b"a\n\n"), None);
        assert_eq!(parse(b"\xff"), None);
    }
}
