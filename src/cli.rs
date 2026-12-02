//! Command line arguments, page selection and command dispatch.

use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::str::FromStr;
use std::time::Instant;

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand};
use serde::Serialize;

use crate::format::{self, OutputFormat, OutputSummary};
use crate::models::{Cache, ModelSet, ModelStatus};
use crate::{Coordinates, ExtractOptions, RecModel, TableMode, TextSource};

/// A set of one-based page numbers parsed from a comma-separated list of ranges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageRange(Vec<(u16, u16)>);

/// An invalid page selection.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PageRangeError {
    /// A component is empty, out of range for the parser or ill-formed.
    #[error("invalid page range {0:?}; use positive page numbers such as 1-5,8")]
    Invalid(String),
    /// The lower endpoint exceeds the upper endpoint.
    #[error("page range {0}-{1} is reversed")]
    Reversed(u16, u16),
    /// A requested page lies beyond the end of the document.
    #[error("page {page} is out of range for a {total_pages}-page PDF")]
    OutOfBounds {
        /// Highest requested page in the invalid range.
        page: u16,
        /// Number of pages in the input PDF.
        total_pages: u16,
    },
}

impl FromStr for PageRange {
    type Err = PageRangeError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let mut parts = Vec::new();
        for part in value.split(',').map(str::trim) {
            let number = |text: &str| {
                let text = text.trim();
                if text.bytes().all(|byte| byte.is_ascii_digit())
                    && let Ok(n) = text.parse::<u16>()
                    && n > 0
                {
                    return Ok(n);
                }
                Err(PageRangeError::Invalid(part.to_owned()))
            };
            let (first, last) = if let Some((first, last)) = part.split_once('-') {
                (number(first)?, number(last)?)
            } else {
                let page = number(part)?;
                (page, page)
            };
            if first > last {
                return Err(PageRangeError::Reversed(first, last));
            }
            parts.push((first, last));
        }
        Ok(Self(parts))
    }
}

impl PageRange {
    /// Resolve a selection to unique page numbers in document order.
    ///
    /// # Errors
    ///
    /// Returns [`PageRangeError::OutOfBounds`] if any page exceeds the page count.
    pub fn resolve(&self, total_pages: u16) -> Result<Vec<u16>, PageRangeError> {
        let mut selected = vec![false; usize::from(total_pages)];
        for &(first, last) in &self.0 {
            if last > total_pages {
                return Err(PageRangeError::OutOfBounds {
                    page: last,
                    total_pages,
                });
            }
            selected[usize::from(first - 1)..usize::from(last)].fill(true);
        }
        Ok((1..=total_pages)
            .zip(selected)
            .filter_map(|(page, selected)| selected.then_some(page))
            .collect())
    }
}

/// Arguments for the `pdf-structure` executable.
#[derive(Debug, Parser)]
#[command(name = "pdf-structure", version, about)]
pub struct Cli {
    /// Override the directory for the ONNX model files.
    #[arg(
        long,
        global = true,
        env = "PDF_STRUCTURE_MODELS_DIR",
        value_name = "DIR"
    )]
    models_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Inspect page dimensions and native text.
    Info {
        #[arg(value_name = "PDF")]
        pdf: PathBuf,
        /// Write the page information as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Extract text and tables as Markdown or JSON.
    Extract(ExtractArgs),
    /// Inspect or populate the model cache.
    Models(ModelArgs),
}

#[derive(Debug, Args)]
struct ExtractArgs {
    #[arg(value_name = "PDF")]
    pdf: PathBuf,
    /// Select pages, for example `1-5,8`. Defaults to all pages.
    #[arg(long, value_name = "RANGE")]
    pages: Option<PageRange>,
    /// Output format.
    #[arg(short = 'f', long, value_enum, default_value_t)]
    format: OutputFormat,
    /// Write the result to this file and print a JSON summary.
    #[arg(short = 'o', long, value_name = "PATH")]
    output: Option<PathBuf>,
    /// Use the smaller mobile text recognizer on OCR pages.
    #[arg(long)]
    fast: bool,
    /// Choose native text, OCR or automatic selection by page.
    #[arg(long, value_enum, default_value_t)]
    text_source: TextSource,
    /// Skip visual table detection and emit text as lines.
    #[arg(long)]
    no_tables: bool,
    /// Minimum confidence for table detection and structure recognition.
    #[arg(long, default_value_t = ExtractOptions::default().table_threshold)]
    table_threshold: f32,
    /// Resolution used to render pages for visual models.
    #[arg(long, default_value_t = ExtractOptions::default().dpi)]
    dpi: f32,
    /// Omit bounding boxes from JSON.
    #[arg(long)]
    no_box: bool,
    /// Indent JSON extraction output.
    #[arg(long)]
    pretty: bool,
}

#[derive(Debug, Args)]
struct ModelArgs {
    /// Include the optional mobile recognizer when checking or pulling.
    #[arg(long, global = true)]
    all: bool,
    #[command(subcommand)]
    action: ModelAction,
}

#[derive(Debug, Subcommand)]
enum ModelAction {
    /// Check model sizes and SHA-256 hashes without downloading.
    Check,
    /// Download required files and verify their integrity.
    Pull,
    /// Print the model cache path.
    Path,
}

/// Execute a parsed command, writing its machine-readable output to the supplied stream.
///
/// # Errors
///
/// Returns an error if the command cannot complete or the output cannot be written.
#[doc(hidden)]
pub fn run(cli: Cli, output: &mut impl Write) -> Result<ExitCode> {
    match cli.command {
        Command::Info { pdf, json } => {
            let info = crate::info(pdf)?;
            if json {
                write_json(&info, output, JsonStyle::Compact)?;
            } else {
                writeln!(output, "{} ({} pages)", info.file_name, info.total_pages)?;
                for page in info.pages {
                    let text_layer = if page.has_text_layer { "yes" } else { "no" };
                    writeln!(
                        output,
                        "Page {}: {:.2} × {:.2} pt, {}°, {} characters, native text: {}",
                        page.page,
                        page.width_pt,
                        page.height_pt,
                        page.rotation,
                        page.char_count,
                        text_layer,
                    )?;
                }
            }
        }
        Command::Extract(args) => run_extract(args, cli.models_dir, output)?,
        Command::Models(args) => {
            return run_models(args, cli.models_dir.as_deref(), output);
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn run_extract(
    mut args: ExtractArgs,
    models_dir: Option<PathBuf>,
    stdout: &mut impl Write,
) -> Result<()> {
    let start = Instant::now();
    let options = ExtractOptions {
        pages: args.pages.take(),
        text_source: args.text_source,
        tables: if args.no_tables {
            TableMode::Skip
        } else {
            TableMode::Detect
        },
        recognition: if args.fast {
            RecModel::Mobile
        } else {
            RecModel::Server
        },
        coordinates: if args.no_box {
            Coordinates::Omit
        } else {
            Coordinates::Include
        },
        dpi: args.dpi,
        table_threshold: args.table_threshold,
        models_dir,
    };
    let result = crate::extract(&args.pdf, &options)?;
    let render = |output: &mut dyn Write| -> Result<()> {
        match args.format {
            OutputFormat::Md => format::write_markdown(&result, output)?,
            OutputFormat::Json => {
                let style = if args.pretty {
                    JsonStyle::Pretty
                } else {
                    JsonStyle::Compact
                };
                write_json(&result, output, style)?;
            }
        }
        Ok(())
    };
    if let Some(path) = args.output.as_deref() {
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
        }
        let mut file = BufWriter::new(
            File::create(path).with_context(|| format!("opening output {}", path.display()))?,
        );
        render(&mut file).with_context(|| format!("writing {}", path.display()))?;
        file.flush()
            .with_context(|| format!("writing {}", path.display()))?;
        let summary = OutputSummary::new(&result, path, args.format, start.elapsed());
        write_json(&summary, stdout, JsonStyle::Compact)?;
    } else {
        render(stdout)?;
    }
    Ok(())
}

fn run_models(
    args: ModelArgs,
    models_dir: Option<&std::path::Path>,
    output: &mut impl Write,
) -> Result<ExitCode> {
    let cache = Cache::new(models_dir)?;
    let set = if args.all {
        ModelSet::All
    } else {
        ModelSet::Core
    };
    match args.action {
        ModelAction::Path => writeln!(output, "{}", cache.models_path().display())?,
        ModelAction::Pull => {
            cache.pull(set)?;
            writeln!(output, "{}", cache.models_path().display())?;
        }
        ModelAction::Check => {
            let mut code = ExitCode::SUCCESS;
            for (path, status) in cache.check(set) {
                match status {
                    ModelStatus::Valid => writeln!(output, "ok\t{path}")?,
                    ModelStatus::Missing => {
                        writeln!(output, "missing\t{path}")?;
                        code = ExitCode::FAILURE;
                    }
                    ModelStatus::Invalid(error) => {
                        writeln!(output, "invalid\t{path}\t{error:#}")?;
                        code = ExitCode::FAILURE;
                    }
                }
            }
            return Ok(code);
        }
    }
    Ok(ExitCode::SUCCESS)
}

#[derive(Clone, Copy)]
enum JsonStyle {
    Compact,
    Pretty,
}

fn write_json(value: &impl Serialize, mut writer: impl Write, style: JsonStyle) -> Result<()> {
    match style {
        JsonStyle::Compact => serde_json::to_writer(&mut writer, value)?,
        JsonStyle::Pretty => serde_json::to_writer_pretty(&mut writer, value)?,
    }
    writeln!(writer)?;
    Ok(())
}
