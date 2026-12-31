use nshs_example::demos::{find, DEMOS};

fn output(name: &str) -> String {
  (find(name)
    .unwrap_or_else(|| panic!("missing demo {name}"))
    .run)()
  .expect("demo failed")
}

#[test]
fn all_demos_registered() {
  assert_eq!(DEMOS.len(), 11);
  assert!(find("unknown").is_none());
  assert_eq!(find("basics").unwrap().title, DEMOS[0].title);
}

#[test]
fn basics() {
  let s = output("basics");
  assert!(s.contains("add(40, 2) = 42"));
  assert!(s.contains("wrong signature ->"));
  assert!(s.contains("host error -> boom at bad"));
  assert!(s.contains("registered host modules appear in .d.ts: true"));
}

#[test]
fn language() {
  let s = output("language");
  assert!(s.contains("[JIT]"));
  assert!(s.contains("[interpreter]"));
  assert!(s.contains("runBasics(): a+b@(4,6)"));
  assert!(s.contains("runGenerics(): box=42"));
  assert!(s.contains("runUnions(): 12.57,12.00,0.00"));
  assert!(s.contains("runControlFlow(): counter=11,12"));
  assert!(s.contains("runBuiltins(): ax3,bx2,cx1"));
}

#[test]
fn diagnostics() {
  let s = output("diagnostics");
  assert!(s.contains("errors.ts: has_errors=true"));
  assert!(s.contains("error[NSHS2001]"));
  assert!(s.contains("@nshs-allow silenced the perf report for allowedAny: true"));
  assert!(s.contains("parseValid(): id=7 total=3.50"));
  assert!(s.contains("SyntaxError: Unexpected end of JSON input"));
  assert!(s.contains("JSON.parse: expected an object, got an array at $"));
  assert!(s.contains("checkedCasts(): ok=three#4"));
}

#[test]
fn host_bridge() {
  let s = output("host_bridge");
  assert!(s.contains("asyncMath: 9,16,25"));
  assert!(s.contains("rooted callbacks: 2"));
  assert!(s.contains("emit ev0 -> [3, 9]"));
  assert!(s.contains("seen by TypeScript: ev0;ev1;ev2;"));
  assert!(s.contains("declare module \"host:math\""));
}

#[test]
fn async_demo() {
  let s = output("async_demo");
  assert!(s.contains("pipeline: all:item-1#7,item-2#14,item-3#21"));
  assert!(s.contains("pipeline:55 | reject:network down | race:3 | settled:fulfilled,rejected"));
  assert!(s.contains("clock now: 1795000000000 ms"));
  assert!(s.contains("timers: 0 -> 11"));
  assert!(s.contains("unhandled rejection: None"));
}

#[test]
fn engines() {
  let s = output("engines");
  assert!(s.contains("jit=true: fib(22)=17711"));
  assert!(s.contains("jit=false: fib(22)=17711"));
  assert!(s.contains("make_native:"));
  assert!(s.contains("fuel: out of fuel"));
  assert!(s.contains("interrupt: execution was interrupted"));
  assert!(s.contains("heap limit:"));
  assert!(s.contains("watch: time budget exceeded"));
}

#[test]
fn gc() {
  let s = output("gc");
  assert!(s.contains("incremental small heap:"));
  assert!(s.contains("stop-the-world small heap:"));
  assert!(s.contains("gc_stress (verify roots):"));
  assert!(s.contains("heap dump (top 6 types):"));
}

#[test]
fn binary() {
  let s = output("binary");
  assert!(s.contains("firstOrNull: [Ty(number[])] => Ty(number | null)"));
  assert!(s.contains("pub struct BinaryModule"));
  assert!(s.contains("jit=true: add=42, greet=hello, nsh, isBig=true, firstOrNull=Some(2)"));
  assert!(s.contains("jit=false: add=42, greet=hello, nsh, isBig=true, firstOrNull=Some(2)"));
  assert!(s.contains("stripped MIR: full="));
  assert!(s.contains("truncated binary rejected:"));
}

#[test]
fn js_output() {
  let s = output("js_output");
  assert!(s.contains("JS modules emitted: 3"));
  assert!(s.contains("main.js ("));
  assert!(s.contains("runtime included: true"));
  assert!(s.contains("import { Money, parsePrice } from \"./models.js\";"));
}

#[test]
fn stdlib() {
  let s = output("stdlib");
  assert!(s.contains("pathsAndOs(): join=/srv/app/out.txt"));
  assert!(s.contains("cryptoAndZlib(): sha256="));
  assert!(s.contains("eventsAndArgs(): events=t1,t2"));
  assert!(s.contains("filesAndUrl(): file=written by nshs"));
  assert!(s.contains("registered TS modules:"));
}

#[test]
fn modules() {
  let s = output("modules");
  assert!(s.contains("multi-file import run(): USD 19.75 | error=currency mismatch"));
  assert!(s.contains("virtual TS module: hi, virtual module"));
  assert!(s.contains("host declarations round-trip:"));
  assert!(s.contains("valid script diagnostics: true"));
  assert!(s.contains("bad script diagnostics: error[NSHS2001]"));
}
