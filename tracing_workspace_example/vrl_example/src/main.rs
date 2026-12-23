use std::{
  env,
  ffi::OsString,
  fs::{self, File},
  io::{self, BufRead, BufReader, BufWriter, Write},
  path::PathBuf,
};

use anyhow::{Context, Result, bail};
use vrl_example::{DEFAULT_PROGRAM, VrlProcessor};

fn main() -> Result<()> {
  let mut arguments = env::args_os().skip(1);
  let mut program_path = None;
  let mut inputs = Vec::new();

  while let Some(argument) = arguments.next() {
    match argument.to_str() {
      Some("-h" | "--help") => {
        println!("Usage: vrl_example [--program FILE.vrl] [FILE.jsonl ... | -]");
        println!("With no input files, process the bundled Vector events. '-' reads stdin.");
        return Ok(());
      }
      Some("--program") => {
        program_path = Some(PathBuf::from(
          arguments.next().context("--program requires a path")?,
        ));
      }
      Some(flag) if flag.starts_with('-') && flag != "-" => bail!("unknown option: {flag}"),
      _ => inputs.push(argument),
    }
  }

  let source = match program_path {
    Some(path) => fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?,
    None => DEFAULT_PROGRAM.to_owned(),
  };
  let mut processor = VrlProcessor::compile(&source)?;
  let mut output = BufWriter::new(io::stdout().lock());
  let mut processed = 0;

  if inputs.is_empty() {
    processed += process_lines(
      include_str!("../examples/vector-events.jsonl").as_bytes(),
      "bundled events",
      &mut processor,
      &mut output,
    )?;
  } else {
    for input in inputs {
      processed += process_input(input, &mut processor, &mut output)?;
    }
  }

  output.flush().context("flush stdout")?;
  eprintln!("processed {processed} events");
  Ok(())
}

fn process_input(
  input: OsString,
  processor: &mut VrlProcessor,
  output: &mut impl Write,
) -> Result<usize> {
  if input == "-" {
    process_lines(io::stdin().lock(), "stdin", processor, output)
  } else {
    let path = PathBuf::from(input);
    let file = File::open(&path).with_context(|| format!("open {}", path.display()))?;
    process_lines(
      BufReader::new(file),
      &path.display().to_string(),
      processor,
      output,
    )
  }
}

fn process_lines(
  input: impl BufRead,
  label: &str,
  processor: &mut VrlProcessor,
  output: &mut impl Write,
) -> Result<usize> {
  let mut processed = 0;
  for (index, line) in input.lines().enumerate() {
    let location = format!("{label}:{}", index + 1);
    let line = line.with_context(|| format!("read {location}"))?;
    if line.trim().is_empty() {
      continue;
    }
    let event =
      serde_json::from_str(&line).with_context(|| format!("invalid JSON at {location}"))?;
    let transformed = processor
      .transform(event)
      .with_context(|| format!("transform {location}"))?;
    serde_json::to_writer(&mut *output, &transformed).context("write JSON to stdout")?;
    writeln!(output).context("write newline to stdout")?;
    processed += 1;
  }
  Ok(processed)
}
