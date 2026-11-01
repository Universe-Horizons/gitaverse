export function renderTree(rows: string[]): string {
  const out: string[] = [];
  const sep = "\n";
  const indent = "  ";
  for (const r of rows) {
    out.push(indent + r.trim());
  }
  return out.join(sep);
}
