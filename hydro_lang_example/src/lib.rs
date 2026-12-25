use hydro_lang::{
  location::{MemberId, cluster::CLUSTER_SELF_ID},
  networking::TCP,
  prelude::*,
};

#[cfg(stageleft_runtime)]
hydro_lang::setup!();

struct Workers;
struct Output;

type WorkerSummary = (MemberId<Workers, u32>, usize, i64);

pub fn run() {
  let mut flow = FlowBuilder::new();
  let workers = flow.cluster::<Workers, u32>();
  let output = flow.process::<Output>();

  let on_workers = workers
    .source_iter(q!(vec![
      (0u32, 10i64),
      (1u32, 7i64),
      (2u32, 4i64),
      (0u32, 3i64),
      (1u32, 9i64),
      (2u32, 8i64),
      (0u32, 6i64),
      (1u32, 2i64),
      (2u32, 5i64),
    ]))
    .filter(q!(move |record: &(u32, i64)| {
      record.0 == CLUSTER_SELF_ID.get_raw_id()
    }));

  let summaries = on_workers
    .fold(
      q!(|| (0usize, 0i64)),
      q!(|acc, value| {
        acc.0 += 1;
        acc.1 += value.1;
      }),
    )
    .into_stream()
    .map(q!(move |(count, sum)| (
      CLUSTER_SELF_ID.clone(),
      count,
      sum
    )))
    .send(&output, TCP.fail_stop().bincode())
    .values()
    .sim_output();

  flow
    .sim()
    .with_cluster_size(&workers, 3)
    .deterministic(async || {
      let mut summaries: Vec<WorkerSummary> = summaries.collect_sorted().await;
      summaries.sort_by_key(|(member, _, _)| member.get_raw_id());

      println!("distributed summaries:");
      for (member, count, sum) in summaries {
        println!(
          "  worker={} records={} sum={}",
          member.get_raw_id(),
          count,
          sum
        );
      }
    });
}
