// Copyright 2025 ecki
// SPDX-License-Identifier: Apache-2.0

use std::error::Error;
use std::fmt::Write;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, CommandFactory, Parser, Subcommand};
use qr_data_exchange::{multi_part, service, DEFAULT_MAX_QR_BYTES};
use tracing::{error, info, Level};

const EXAMPLES: &str = "\
Examples:
  # Generate QR code(s) from a single file
  qr-data-exchange generate -i small_file.txt -o qrcode.png

  # Generate QR code(s) from multiple files and/or a folder
  qr-data-exchange generate -i file_a.txt file_b.pdf some_folder/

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

#[derive(Args)]
struct GenerateArgs {
    /// Input file(s) and/or directory(ies)
    #[arg(short, long, required = true, num_args = 1..)]
    input: Vec<PathBuf>,
    /// Output file/prefix for QR code(s) (default: derived from input)
    #[arg(short, long)]
    output: Option<PathBuf>,
    /// Password (will be requested interactively if not provided)
    #[arg(short, long)]
    password: Option<String>,
    /// Maximum size per QR code in bytes
    #[arg(long, default_value_t = DEFAULT_MAX_QR_BYTES)]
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
    /// Password (will be requested interactively if not provided)
    #[arg(short, long)]
    password: Option<String>,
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
    /// Password (will be requested interactively if not provided)
    #[arg(short, long)]
    password: Option<String>,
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

fn ask_password(argument: Option<String>) -> Result<String> {
    let password = match argument.filter(|p| !p.is_empty()) {
        Some(password) => password,
        None => rpassword::prompt_password("Enter password: ")
            .map_err(|e| format!("Password could not be read: {e}"))?,
    };
    if password.is_empty() {
        return Err("Password cannot be empty.".into());
    }
    Ok(password)
}

fn check_exists(paths: &[PathBuf]) -> Result<()> {
    match paths.iter().find(|path| !path.exists()) {
        Some(path) => Err(format!("Input path not found: {}", path.display()).into()),
        None => Ok(()),
    }
}

fn generate(args: GenerateArgs) -> Result<()> {
    check_exists(&args.input)?;
    let password = ask_password(args.password)?;
    let texts = multi_part::serialize_paths(&args.input, &password, args.max_size)?;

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

fn extract(texts: &[String], password: Option<String>, output: &Path) -> Result<()> {
    let password = ask_password(password)?;
    let files = service::decrypt_to_dir(texts, &password, output)?;
    info!("{} file(s) extracted to: {}", files.len(), output.display());
    for file in files {
        info!("  {}", file.display());
    }
    Ok(())
}
