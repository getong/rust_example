// A module compiled ahead of time into a `.nshsc` binary and also emitted
// as JavaScript for a browser engine (Vm::compile_js).

interface Product {
  sku: string;
  price: number;
  qty: number;
}

export function add(a: number, b: number): number {
  return a + b;
}

export function greet(name: string): string {
  return `hello, ${name}`;
}

export function isBig(n: number): boolean {
  return n > 1000;
}

export function firstOrNull(xs: number[]): number | null {
  return xs.length === 0 ? null : xs[0];
}

export function totals(json: string, tax: number): string {
  const items = JSON.parse<Product[]>(json);
  const subtotal = items.reduce((s, p) => s + p.price * p.qty, 0);
  return (subtotal * (1 + tax)).toFixed(2);
}

export function wordCount(text: string): number {
  return text.split(/\s+/).filter((w) => w.length > 0).length;
}

export function double(xs: number[]): number[] {
  return xs.map((x) => x * 2);
}
