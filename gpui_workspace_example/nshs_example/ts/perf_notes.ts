// nshs points out dynamic operations that cost performance (P1 / P2 notes).
// `// @nshs-allow CODE` silences a specific note when it is intentional.

export function dynamicAny(x: any): number {
  return x.a.b + 1;
}

export function allowedAny(x: any): number {
  // @nshs-allow NSHS-P2001 NSHS-P2006
  return x.value * 2;
}

export function addedLater(): number {
  const o: { a: number } = { a: 1 };
  const wide: any = o;
  wide.b = 2;
  return o.a;
}

export function fastPath(xs: number[]): number {
  let sum = 0;
  for (const x of xs) sum += x;
  return sum;
}
