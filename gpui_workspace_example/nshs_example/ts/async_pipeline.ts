// Async TypeScript: awaiting Rust host futures, Promise combinators,
// timers, and host-controlled time (Vm::set_clock).

import { delay, fetchRecord, failLater, pipeline } from "host:async";

interface RecordItem {
  id: number;
  name: string;
  score: number;
}

export const results: string[] = [];

async function loadOne(id: number): Promise<string> {
  const json = await fetchRecord(id);
  const rec = JSON.parse<RecordItem>(json);
  return `${rec.name}#${rec.score}`;
}

export async function runPipeline(): Promise<void> {
  const started = Date.now();
  const items = await Promise.all([loadOne(1), loadOne(2), loadOne(3)]);
  results.push("all:" + items.join(","));

  const sum = await pipeline(5);
  results.push("pipeline:" + sum);

  let rejection = "";
  try {
    await failLater("network down");
  } catch (e) {
    if (e instanceof Error) rejection = e.message;
  }
  results.push("reject:" + rejection);

  const raced = await Promise.race([delay(3), delay(20)]);
  results.push("race:" + raced);

  const settled = await Promise.allSettled([delay(1), failLater("nope")]);
  results.push(
    "settled:" + settled.map((r) => r.status).join(","),
  );

  results.push("elapsed:" + (Date.now() - started));
  results.push("perf:" + Math.round(performance.now()));
}

export function startPipeline(): void {
  void runPipeline();
}

export function report(): string {
  return results.join(" | ");
}

// A timer-driven flow: the host drives timers with Vm::run_timers or
// Vm::block_on_idle.
let ticks = 0;
export function timerCount(): number {
  return ticks;
}
export function startTimers(): void {
  setTimeout((): void => {
    ticks += 1;
    setTimeout((): void => {
      ticks += 10;
    }, 5);
  }, 5);
}
