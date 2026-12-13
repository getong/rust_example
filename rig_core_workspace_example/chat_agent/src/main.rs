mod agent;
mod config;
mod embedding;
mod search;

use std::{
  env,
  io::{BufRead, Write},
  path::Path,
};

use anyhow::{Context, Result, bail, ensure};
use tokio::sync::mpsc;

use crate::{agent::ChatAgent, config::Config};

const HELP: &str = "DeepSeek + Qdrant UE58 Chat Agent
用法:
  chat_agent                         交互式对话，按需检索 UE58 知识库
  chat_agent --ask '问题'             单次提问，回答输出到 stdout
  chat_agent --chat-only              纯聊天，不连接 Qdrant 或 embedding 服务
  chat_agent --chat-only --ask '问题'
  chat_agent --help

交互命令: /help、/clear、/exit（也支持 exit、quit）；Ctrl+C 退出。
配置读取 chat_agent/.env，已设置的环境变量优先。详见 .env.example 和 README.md。";

#[derive(Default)]
struct Options {
  chat_only: bool,
  question: Option<String>,
  help: bool,
}

impl Options {
  fn parse(arguments: impl IntoIterator<Item = String>) -> Result<Self> {
    let mut options = Self::default();
    let mut arguments = arguments.into_iter();
    while let Some(argument) = arguments.next() {
      match argument.as_str() {
        "-h" | "--help" => options.help = true,
        "--chat-only" => options.chat_only = true,
        "--ask" => {
          ensure!(options.question.is_none(), "--ask 只能指定一次");
          let question = arguments.next().context("--ask 需要用引号括起来的问题")?;
          ensure!(!question.trim().is_empty(), "问题不能为空");
          options.question = Some(question);
        }
        _ => bail!("未知参数 {argument}；使用 --help 查看用法"),
      }
    }
    Ok(options)
  }
}

#[tokio::main]
async fn main() -> Result<()> {
  let options = Options::parse(env::args().skip(1))?;
  if options.help {
    println!("{HELP}");
    return Ok(());
  }
  match dotenvy::from_path(Path::new(env!("CARGO_MANIFEST_DIR")).join(".env")) {
    Ok(()) => {}
    Err(dotenvy::Error::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {}
    Err(error) => return Err(error).context("无法读取 chat_agent/.env"),
  }
  let config = Config::from_env(options.chat_only)?;
  let mut agent = ChatAgent::new(&config)?;
  let session = async {
    if let Some(question) = options.question {
      println!("{}", agent.ask(&question).await?);
      return Ok(());
    }
    eprintln!("DeepSeek Chat Agent | 模型: {}", config.model);
    eprintln!(
      "模式: {} | /help 查看命令",
      if options.chat_only {
        "纯聊天"
      } else {
        "Qdrant 知识库检索"
      }
    );
    let mut lines = input_lines();
    loop {
      print!("you> ");
      std::io::stdout().flush().context("无法刷新终端输出")?;
      let Some(line) = lines.recv().await else {
        break;
      };
      let line = line.context("无法读取输入")?;
      let question = line.trim();
      match question {
        "" => continue,
        "/exit" | "exit" | "quit" => break,
        "/help" => {
          println!("{HELP}");
          continue;
        }
        "/clear" => {
          agent.clear();
          println!("已清空会话。");
          continue;
        }
        _ => {}
      }
      match agent.ask(question).await {
        Ok(answer) => println!("assistant> {answer}\n"),
        Err(error) => eprintln!("本轮失败: {error:#}\n可修改问题重试，或用 /clear 清空会话。"),
      }
    }
    Ok::<_, anyhow::Error>(())
  };
  tokio::select! {
    result = session => result,
    signal = tokio::signal::ctrl_c() => {
      signal.context("无法监听 Ctrl+C")?;
      eprintln!("\n已退出。");
      Ok(())
    }
  }
}

fn input_lines() -> mpsc::Receiver<std::io::Result<String>> {
  let (sender, receiver) = mpsc::channel(1);
  std::thread::spawn(move || {
    for line in std::io::stdin().lock().lines() {
      if sender.blocking_send(line).is_err() {
        break;
      }
    }
  });
  receiver
}

#[cfg(test)]
mod tests;
