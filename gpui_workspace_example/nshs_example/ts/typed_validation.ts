// Types mean something at run time in nshs.
// `JSON.parse<T>` parses JSON into the shape of T; top-level kind mismatches
// (e.g. an array where an object is expected) report the exact JSON path, and
// field values are checked when they are used as their declared types.

interface Item {
  name: string;
  price: number;
  tags?: string[];
}

interface Order {
  id: number;
  items: Item[];
  note: string | null;
  paid: boolean;
}

const ORDER_JSON =
  '{"id":7,"items":[{"name":"cpu","price":1.5,"tags":["x","y"]},{"name":"mem","price":2}],"note":null,"paid":true}';

export function parseValid(): string {
  const order = JSON.parse<Order>(ORDER_JSON);
  const total = order.items.reduce((sum, it) => sum + it.price, 0);
  const firstTags = order.items[0].tags ?? [];
  return `id=${order.id} total=${total.toFixed(2)} tags=${firstTags.join("+")} note=${order.note} paid=${order.paid}`;
}

export function parseInvalid(): string {
  const cases = [
    '{"id":"7","items":[],"note":null,"paid":true}',
    '{"id":1,"items":[],"note":null}',
    '{"id":1,',
    "[1]",
    '{"id":"abc","items":[],"note":null,"paid":true}',
    '{"id":1,"items":[{"name":"n","price":"bad"}],"note":null,"paid":true}',
  ];
  const out: string[] = [];
  for (const text of cases) {
    try {
      const value = JSON.parse<Order>(text);
      const doubled = value.id * 2;
      const prices = value.items.reduce((s, it) => s + it.price * 2, 0);
      out.push(`ok(id*2=${doubled},prices*2=${prices},paid=${value.paid})`);
    } catch (e) {
      if (e instanceof Error) out.push(`${e.name}: ${e.message}`);
    }
  }
  return out.join(" || ");
}

export function parsePrimitives(): string {
  const xs = JSON.parse<number[]>("[1, 2.5, -3e2]");
  const t = JSON.parse<{ a: (number | null)[]; s: string }>('{"s":"hi","a":[1,null,3]}');
  const record = JSON.parse<Record<string, number[]>>('{"b":[1],"a":[2,3]}');
  return [
    xs.map((n) => n.toFixed(1)).join(","),
    `${t.s}:${t.a.map((v) => v ?? "null").join("/")}`,
    Object.keys(record).join(","),
  ].join(" | ");
}

// Casting through `unknown` is checked at the boundary when the value is
// used as a typed value.
export function checkedCasts(): string {
  const value: unknown = JSON.parse('{"count": 3, "label": "three"}');
  const obj = value as { count: number; label: string };
  let bad = "";
  const wrong: unknown = JSON.parse('{"count": "not-a-number", "label": "x"}');
  try {
    const o = wrong as { count: number; label: string };
    bad = String(o.count + 1);
  } catch (e) {
    if (e instanceof Error) bad = `${e.name}: ${e.message}`;
  }
  return `ok=${obj.label}#${obj.count + 1} | ${bad}`;
}
