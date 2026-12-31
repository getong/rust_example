// A tour of the TypeScript language as nshs checks and runs it.
// No transpilation to JS and no tsc: nshs parses, type-checks, and compiles
// this file directly into bytecode / native code.

export interface Point {
  x: number;
  y: number;
}

export interface Named {
  name: string;
}

export interface NamedPoint extends Point, Named {}

class Vec2 implements Point, Named {
  constructor(
    public x: number,
    public y: number,
    public name: string = "v",
  ) {}

  get length(): number {
    return Math.sqrt(this.x * this.x + this.y * this.y);
  }

  set length(v: number) {
    const scale = v / (this.length || 1);
    this.x *= scale;
    this.y *= scale;
  }

  add(other: NamedPoint): Vec2 {
    return new Vec2(this.x + other.x, this.y + other.y, this.name + "+" + other.name);
  }

  static zero(): Vec2 {
    return new Vec2(0, 0, "zero");
  }
}

class Vec3 extends Vec2 {
  constructor(x: number, y: number, public z: number, name: string = "v3") {
    super(x, y, name);
  }

  override get length(): number {
    return Math.sqrt(this.x * this.x + this.y * this.y + this.z * this.z);
  }
}

// --- Generics, constraints, keyof, mapped & conditional types ------------

class Box<T> {
  constructor(public value: T) {}
  map<U>(f: (value: T) => U): Box<U> {
    return new Box(f(this.value));
  }
  get(): T {
    return this.value;
  }
}

type HasLength = { length: number };
type Keys<T> = keyof T;
type Optional<T> = { [K in keyof T]?: T[K] };
type PickName<T> = Pick<T, "name">;
type Unwrap<T> = T extends Box<infer U> ? U : never;

function measure<T extends HasLength>(x: T): number {
  return x.length;
}

function first<T>(xs: T[]): T | undefined {
  return xs.length > 0 ? xs[0] : undefined;
}

function compact<T>(xs: (T | null | undefined)[]): T[] {
  const out: T[] = [];
  for (const x of xs) {
    if (x !== null && x !== undefined) out.push(x);
  }
  return out;
}

// --- Discriminated unions and narrowing ---------------------------------

type Shape =
  | { kind: "circle"; r: number }
  | { kind: "rect"; w: number; h: number }
  | { kind: "point" };

function area(s: Shape): number {
  switch (s.kind) {
    case "circle":
      return Math.PI * s.r * s.r;
    case "rect":
      return s.w * s.h;
    case "point":
      return 0;
  }
}

function describeValue(v: string | number | boolean | null): string {
  if (v === null) return "null";
  if (typeof v === "string") return `str:${v.toUpperCase()}`;
  if (typeof v === "number") return `num:${v.toFixed(2)}`;
  return v ? "bool:true" : "bool:false";
}

// --- Errors, closures, generators, iterators -----------------------------

class ValidationError extends Error {
  constructor(public code: number, message: string) {
    super(message);
    this.name = "ValidationError";
  }
}

function* fibonacci(limit: number): Generator<number, number, void> {
  let a = 0;
  let b = 1;
  let n = 0;
  while (n < limit) {
    yield a;
    const next = a + b;
    a = b;
    b = next;
    n++;
  }
  return a;
}

function makeCounter(start: number): () => number {
  let n = start;
  return () => ++n;
}

function applyMany(x: number, ...fs: ((n: number) => number)[]): number {
  let r = x;
  for (const f of fs) r = f(r);
  return r;
}

// --- Built-ins: Map, Set, RegExp, Date, BigInt, typed arrays -------------

function collections(): string {
  const counts = new Map<string, number>();
  for (const word of ["a", "b", "a", "c", "b", "a"]) {
    counts.set(word, (counts.get(word) ?? 0) + 1);
  }
  const unique = new Set<string>(counts.keys());
  const sorted = [...unique].sort();
  const pairs = sorted.map((k) => `${k}=${counts.get(k)}`);
  const re = /^([a-z]+)=(\d+)$/;
  const matched = pairs.map((p) => re.exec(p)!);
  return matched.map((m) => `${m[1]}x${m[2]}`).join(",");
}

function primitives(): string {
  const bytes = new Uint8Array([10, 20, 30, 40]);
  const sumBytes = bytes.reduce((a, b) => a + b, 0);
  const big = 9007199254740993n + 7n;
  const d = new Date(Date.UTC(2026, 11, 31));
  const parts = [d.getUTCFullYear(), d.getUTCMonth() + 1, d.getUTCDate()].join("-");
  return `${sumBytes}|${big.toString()}|${parts}|${Math.max(1, 9, 3)}`;
}

// --- Exported functions called by the Rust host --------------------------

export function runBasics(): string {
  const p = new Vec2(3, 4, "a");
  const q = p.add(new Vec2(1, 2, "b"));
  const v3 = new Vec3(1, 2, 2);
  p.length = 10;
  const [x, y] = [q.x, q.y];
  const { x: px, y: py } = p;
  const label = `${q.name}@(${x},${y})`;
  return [
    label,
    `scaled=${px.toFixed(0)},${py.toFixed(0)}`,
    `v3=${v3.length.toFixed(3)}`,
    `zero=${Vec2.zero().name}`,
  ].join(" | ");
}

export function runGenerics(): string {
  const boxed: Box<number> = new Box(21).map((n) => n * 2);
  const unwrapped: Unwrap<Box<number>> = boxed.get();
  const partial: Optional<Point> = { x: 5 };
  const named: PickName<NamedPoint> = { name: "origin" };
  const k: Keys<Point> = "y";
  return [
    `box=${unwrapped}`,
    `measure=${measure([1, 2, 3])}`,
    `first=${first([7, 8]) ?? -1}`,
    `compact=${compact([1, null, 2, undefined, 3]).join("/")}`,
    `partial=${partial.x},${partial.y}`,
    `named=${named.name}`,
    `key=${k}`,
  ].join(" | ");
}

export function runUnions(): string {
  const shapes: Shape[] = [
    { kind: "circle", r: 2 },
    { kind: "rect", w: 3, h: 4 },
    { kind: "point" },
  ];
  return (
    shapes.map((s) => area(s).toFixed(2)).join(",") +
    " | " +
    [
      describeValue("hi"),
      describeValue(3.14159),
      describeValue(true),
      describeValue(false),
      describeValue(null),
    ].join(",")
  );
}

export function runControlFlow(): string {
  const counter = makeCounter(10);
  const piped = applyMany(3, (n) => n + 5, (n) => n * 2, (n) => n - 1);
  const seq: number[] = [];
  const gen = fibonacci(7);
  for (const n of gen) seq.push(n);
  const again = gen.next();
  let caught = "";
  try {
    throw new ValidationError(422, "bad field");
  } catch (e) {
    if (e instanceof ValidationError) {
      caught = `${e.name}:${e.code}:${e.message}`;
    }
  } finally {
    caught += ":done";
  }
  return `counter=${counter()},${counter()} | piped=${piped} | fib=${seq.join(",")} ret=${again.value} | ${caught}`;
}

export function runBuiltins(): string {
  return `${collections()} | ${primitives()}`;
}
