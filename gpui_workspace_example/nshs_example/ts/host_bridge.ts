// Rust extensions look like ordinary typed TypeScript modules.
// This file uses procedurally generated modules, hand-written HostModule
// functions, opaque host classes, callbacks, dynamic `any` values and
// global raw host functions.

import { clamp, byteLen, repeatText, join, gcd, isPrime, firstOrNull, prefix, squareLater } from "host:math";
import { Rect, unit } from "host:shapes";
import { forEach, map, onEvent, mapValues, typeName } from "host:iter";
import { Ledger } from "host:state";

export function mathModule(): string {
  let bad = "";
  try {
    repeatText("x", -1);
  } catch (e) {
    if (e instanceof RangeError) bad = e.message;
  }
  let gcdBad = "";
  try {
    gcd(-1, 4);
  } catch (e) {
    if (e instanceof RangeError) gcdBad = e.message;
  }
  return [
    `clamp=${clamp(150, 0, 100)}`,
    `bytes=${byteLen("héllo")}`,
    `repeat=${repeatText("ab", 3)}`,
    `join=${join(["a", "b", "c"], "-")}`,
    `gcd=${gcd(48, 18)}`,
    `prime=${isPrime(97) && !isPrime(100)}`,
    `first=${firstOrNull([2.5]) ?? -1}/${firstOrNull([]) ?? -1}`,
    `prefix=${prefix("world")}`,
    `range=${bad}`,
    `gcdRange=${gcdBad}`,
  ].join(" | ");
}

export function shapesModule(): string {
  const r = new Rect(unit() * 2, 3);
  const s = new Rect(4, 6);
  r.scaleBy(2);
  let bad = "";
  try {
    new Rect(-1, 1);
  } catch (e) {
    if (e instanceof RangeError) bad = e.message;
  }
  return [
    `area=${r.area()}`,
    `perimeter=${r.perimeter()}`,
    `describe=${r.describe("r")}`,
    `same=${r.sameSize(s)}`,
    `ctorError=${bad}`,
  ].join(" | ");
}

let total = 0;
forEach([1, 2, 3, 4], (x: number): void => {
  total += x * x;
});

export function callbacks(): string {
  const shouted = map(["a", "bc", "def"], (s: string): string => s + s.length + "!");
  let caught = "";
  try {
    forEach([1, 2, 3], (x: number): void => {
      if (x == 2) throw new RangeError("stop at " + x);
    });
  } catch (e) {
    if (e instanceof RangeError) caught = e.message;
  }
  const mapped = mapValues({ a: 1, b: 2, c: 3 }, (n: number): number => n * 10);
  return [
    `squares=${total}`,
    `shout=${shouted.join("/")}`,
    `caught=${caught}`,
    `anyMap=${JSON.stringify(mapped)}`,
    `type=${typeName(42)},${typeName("x")},${typeName(null)}`,
  ].join(" | ");
}

// These callbacks are pinned in Rust with `Root<TsFunc>` at load time.
let seen = "";
onEvent((name: string): number => {
  seen += name + ";";
  return name.length;
});
onEvent((name: string): number => {
  return name.repeat(3).length;
});

export function seenEvents(): string {
  return seen;
}

export function ledgerClass(): string {
  const ledger = new Ledger(100);
  const afterA = ledger.add("salary", 250);
  const afterB = ledger.add("rent", -120);
  let bad = "";
  try {
    ledger.add("zero", 0);
  } catch (e) {
    if (e instanceof RangeError) bad = e.message;
  }
  return [
    `balance=${ledger.balance()}`,
    `steps=${afterA},${afterB}`,
    `count=${ledger.count()}`,
    `summary=${ledger.summary()}`,
    `largest=${ledger.largest() ?? -1}`,
    `error=${bad}`,
  ].join(" | ");
}

export function rawGlobals(): string {
  let bad = "";
  try {
    failHost();
  } catch (e) {
    if (e instanceof Error) bad = e.message;
  }
  return `${shout("hello from ts")} | ${bad}`;
}

export let asyncMath: string = "";
export function getAsyncMath(): string {
  return asyncMath;
}
export async function runAsyncModule(): Promise<void> {
  const values = await Promise.all([squareLater(3), squareLater(4), squareLater(5)]);
  asyncMath = values.join(",");
}

export function startAsyncModule(): void {
  void runAsyncModule();
}
