// Allocation churn to show incremental garbage collection and heap stats.

export function churn(n: number): string {
  let keep = "";
  let total = 0;
  const live: { id: number; text: string }[] = [];
  for (let i: number = 0; i < n; i++) {
    const text = "value " + i + " " + (i * 2) + " " + "x".repeat(8);
    total += text.length;
    if (i % 5000 === 0) {
      keep += text[0];
      live.push({ id: i, text });
    }
    const box = { a: i, b: text, c: [i, i + 1] };
    total += box.a + box.c[1];
  }
  return `${total}:${keep.length}:${live.length}:${live[0].text.length}`;
}
