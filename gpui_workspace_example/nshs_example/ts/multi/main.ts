import { Money, parsePrice } from "./models";
import { formatTotal } from "./format";

export function run(): string {
  const a = parsePrice('{"amount":12.5,"currency":"USD"}');
  const b = parsePrice('{"amount":7.25,"currency":"USD"}');
  const items = [new Money(a.amount, a.currency), new Money(b.amount, b.currency)];
  let bad = "";
  try {
    items[0].add(new Money(1, "EUR"));
  } catch (e) {
    if (e instanceof RangeError) bad = e.message;
  }
  return `${formatTotal(items)} | error=${bad}`;
}
