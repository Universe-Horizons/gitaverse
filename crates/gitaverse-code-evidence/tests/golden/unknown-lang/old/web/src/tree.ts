export function renderTree(rows: string[]): string {
  const out: string[] = [];
  const sep = "\n";
  const indent = "  ";
  for (const r of rows) {
    out.push(indent + r);
  }
  return out.join(sep);
}
