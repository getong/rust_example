use hydro_lang::{
  live_collections::stream::{ExactlyOnce, TotalOrder},
  networking::TCP,
  prelude::*,
  sim_hooks::{BatchHook, OnProcess},
};

#[cfg(stageleft_runtime)]
hydro_lang::setup!();

struct Ingress;
struct Worker0;
struct Worker1;
struct Worker2;
struct Aggregator;
struct Sink;

type Record = (u64, i64);
type WorkerSummary = (u32, usize, i64);

fn worker_summary<'a, Worker>(
  input: Stream<Record, Tick<Process<'a, Worker>>, Bounded>,
  worker_id: u32,
  aggregator: &Process<'a, Aggregator>,
) -> Stream<WorkerSummary, Process<'a, Aggregator>>
where
  Worker: 'a,
{
  input
    .fold(
      q!(|| (0usize, 0i64)),
      q!(|acc, (_record_id, value)| {
        acc.0 += 1;
        acc.1 += value;
      }),
    )
    .into_stream()
    .all_ticks()
    .map(q!(move |(count, sum)| (worker_id, count, sum)))
    .send(aggregator, TCP.fail_stop().bincode())
}

pub fn run() {
  let node_id = std::env::var("HYDRO_NODE_ID").unwrap_or_else(|_| "single".to_owned());
  let mut flow = FlowBuilder::new();
  let ingress = flow.process::<Ingress>();
  let worker0 = flow.process::<Worker0>();
  let worker1 = flow.process::<Worker1>();
  let worker2 = flow.process::<Worker2>();
  let aggregator = flow.process::<Aggregator>();
  let sink = flow.process::<Sink>();

  let worker0_batch: BatchHook<Record, TotalOrder, ExactlyOnce, OnProcess<Worker0>> =
    flow.sim_hook();
  let worker1_batch: BatchHook<Record, TotalOrder, ExactlyOnce, OnProcess<Worker1>> =
    flow.sim_hook();
  let worker2_batch: BatchHook<Record, TotalOrder, ExactlyOnce, OnProcess<Worker2>> =
    flow.sim_hook();

  let worker0_tick = worker0.tick();
  let worker1_tick = worker1.tick();
  let worker2_tick = worker2.tick();

  let worker0_input = ingress
    .source_iter(q!(vec![(0u64, 10i64), (3u64, 3i64), (6u64, 6i64)]))
    .send(&worker0, TCP.fail_stop().bincode())
    .batch(
      &worker0_tick,
      nondet!(
        /// worker 0 input window
        hook = worker0_batch
      ),
    );
  let worker1_input = ingress
    .source_iter(q!(vec![(1u64, 7i64), (4u64, 9i64), (7u64, 2i64)]))
    .send(&worker1, TCP.fail_stop().bincode())
    .batch(
      &worker1_tick,
      nondet!(
        /// worker 1 input window
        hook = worker1_batch
      ),
    );
  let worker2_input = ingress
    .source_iter(q!(vec![(2u64, 4i64), (5u64, 8i64), (8u64, 5i64)]))
    .send(&worker2, TCP.fail_stop().bincode())
    .batch(
      &worker2_tick,
      nondet!(
        /// worker 2 input window
        hook = worker2_batch
      ),
    );

  let worker_summaries = worker_summary(worker0_input, 0, &aggregator)
    .merge_unordered(worker_summary(worker1_input, 1, &aggregator))
    .merge_unordered(worker_summary(worker2_input, 2, &aggregator));

  let output = worker_summaries
    .map(q!(|(worker_id, count, sum)| (worker_id, count, sum)))
    .send(&sink, TCP.fail_stop().bincode())
    .sim_output();

  flow.sim().deterministic(async || {
    worker0_batch.auto_pause();
    worker1_batch.auto_pause();
    worker2_batch.auto_pause();

    worker0_batch.release(3).await;
    worker1_batch.release(3).await;
    worker2_batch.release(3).await;

    let mut summaries: Vec<WorkerSummary> = output.collect_sorted().await;
    summaries.sort_by_key(|(worker_id, _, _)| *worker_id);

    println!("[node={node_id}] networked distributed summaries:");
    for (worker_id, count, sum) in summaries {
      println!("  worker={} records={} sum={}", worker_id, count, sum);
    }
  });
}
