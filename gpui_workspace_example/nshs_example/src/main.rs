use std::process::ExitCode;

fn cli(args: &[String]) -> Result<String, Box<dyn std::error::Error>> {
  match args.first().map(String::as_str) {
    None | Some("--cli") | Some("all") => {
      let mut out = String::new();
      for demo in nshs_example::demos::DEMOS {
        out.push_str(&(demo.run)()?);
        out.push('\n');
      }
      Ok(out)
    }
    Some("list") => {
      let mut out = String::from("demos:\n");
      for demo in nshs_example::demos::DEMOS {
        out.push_str(&format!("  {:<14} {}\n", demo.name, demo.title));
      }
      Ok(out)
    }
    Some(name) => match nshs_example::demos::find(name) {
      Some(demo) => (demo.run)(),
      None => Err(format!("unknown demo `{name}`; run `nshs_example list`").into()),
    },
  }
}

fn main() -> ExitCode {
  let args: Vec<String> = std::env::args().skip(1).collect();
  let is_cli = args.first().is_some_and(|arg| {
    arg == "--cli" || arg == "all" || arg == "list" || nshs_example::demos::find(arg).is_some()
  });
  if !is_cli {
    if !args.is_empty() {
      eprintln!("error: unknown argument `{}`", args[0]);
      return ExitCode::FAILURE;
    }
    nshs_example::gui::run();
    return ExitCode::SUCCESS;
  }
  match cli(&args) {
    Ok(report) => {
      print!("{report}");
      ExitCode::SUCCESS
    }
    Err(e) => {
      eprintln!("error: {e}");
      ExitCode::FAILURE
    }
  }
}
