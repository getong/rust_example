import { Money } from "./models";

export function formatTotal(moneys: Money[]): string {
  const total = moneys.reduce((acc, m) => acc.add(m), new Money(0, "USD"));
  return total.format();
}
