use std::{
  cell::RefCell,
  rc::Rc,
  time::{Duration, Instant},
};

use boa_engine::{
  Context, JsArgs, JsResult, JsValue, Source,
  context::ContextBuilder,
  job::{Job, JobExecutor, SimpleJobExecutor},
  js_string,
  native_function::NativeFunction,
  property::Attribute,
};
use boa_runtime::Console;
use smol::{LocalExecutor, future};

/// An event queue that also drives futures to completion.
struct Queue {
  executor: LocalExecutor<'static>,
  jobs: Rc<SimpleJobExecutor>,
}

impl Queue {
  fn new(executor: LocalExecutor<'static>) -> Self {
    Self {
      executor,
      jobs: Rc::new(SimpleJobExecutor::new()),
    }
  }
}

impl JobExecutor for Queue {
  fn enqueue_job(self: Rc<Self>, job: Job, context: &mut Context) {
    Rc::clone(&self.jobs).enqueue_job(job, context);
  }

  fn run_jobs(self: Rc<Self>, context: &mut Context) -> JsResult<()> {
    future::block_on(self.run_jobs_async(&RefCell::new(context)))
  }

  async fn run_jobs_async(self: Rc<Self>, context: &RefCell<&mut Context>) -> JsResult<()> {
    self
      .executor
      .run(Rc::clone(&self.jobs).run_jobs_async(context))
      .await
  }
}

// Example async code.
async fn delay(
  _this: &JsValue,
  args: &[JsValue],
  context: &RefCell<&mut Context>,
) -> JsResult<JsValue> {
  let millis = args.get_or_undefined(0).to_u32(&mut context.borrow_mut())?;
  println!("Delaying for {millis} milliseconds ...");
  let now = Instant::now();
  smol::Timer::after(Duration::from_millis(u64::from(millis))).await;
  let elapsed = now.elapsed().as_secs_f64();
  Ok(elapsed.into())
}

/// Adds the custom runtime to the context.
fn add_runtime(context: &mut Context) {
  // First add the `console` object, to be able to call `console.log()`.
  let console = Console::init(context);
  context
    .register_global_property(js_string!(Console::NAME), console, Attribute::all())
    .expect("the console builtin shouldn't exist");

  // Then, bind the defined async function to the ECMAScript function "delay".
  context
    .register_global_builtin_callable(js_string!("delay"), 1, NativeFunction::from_async_fn(delay))
    .expect("the delay builtin shouldn't exist");
}

fn main() -> JsResult<()> {
  // Initialize the required executors and the context
  let executor = LocalExecutor::new();
  let queue = Queue::new(executor);
  let context = &mut ContextBuilder::new().job_executor(Rc::new(queue)).build()?;

  // Then, add a custom runtime.
  add_runtime(context);

  // Multiple calls to multiple async timers.
  let script = r"
        function print(elapsed) {
            console.log(`Finished. elapsed time: ${elapsed * 1000} ms`)
        }
        delay(1000).then(print);
        delay(500).then(print);
        delay(200).then(print);
        delay(600).then(print);
        delay(30).then(print);
    ";

  let now = Instant::now();
  context.eval(Source::from_bytes(script))?;

  // Important to run this after evaluating, since this is what triggers to run the enqueued jobs.
  context.run_jobs()?;

  println!("Total elapsed time: {:?}", now.elapsed());

  // Example output:

  // Delaying for 1000 milliseconds ...
  // Delaying for 500 milliseconds ...
  // Delaying for 200 milliseconds ...
  // Delaying for 600 milliseconds ...
  // Delaying for 30 milliseconds ...
  // Finished. elapsed time: 30.073821000000002 ms
  // Finished. elapsed time: 200.079116 ms
  // Finished. elapsed time: 500.10745099999997 ms
  // Finished. elapsed time: 600.098433 ms
  // Finished. elapsed time: 1000.118099 ms
  // Total elapsed time: 1.002628715s

  // The queue concurrently drove several timers to completion!
  Ok(())
}
