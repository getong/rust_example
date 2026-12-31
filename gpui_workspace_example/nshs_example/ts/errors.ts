// Deliberately broken TypeScript to show nshs's compile-time diagnostics:
// the checker reports the exact source location and suggests a fix.

interface Config {
  retries: number;
  name: string;
}

const config: Config = { retries: "three", name: 42 };

export function wrongArgs(a: number): string {
  return a;
}

export function missingReturn(): number {
  return "nope";
}
